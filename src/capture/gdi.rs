//! GDI virtual-desktop snapshot capture using a top-down 32bpp `CreateDIBSection`.

use std::ptr;

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
    SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::capture::cursor;
use crate::capture::{CaptureBackend, CaptureOptions, CaptureOutput};
use crate::error::{AppError, Result};
use crate::image::{BYTES_PER_PIXEL, Bitmap, RectPx};
use crate::log_debug;

/// RAII wrapper for the desktop screen DC acquired via `GetDC(None)`.
struct ScreenDc(HDC);

impl ScreenDc {
    fn acquire() -> Result<Self> {
        // SAFETY: Passing `None` acquires the display DC for the entire virtual screen.
        let hdc = unsafe { GetDC(None) };
        if hdc.is_invalid() {
            return Err(AppError::last_win32("GetDC(None)"));
        }
        Ok(Self(hdc))
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: Balances `GetDC(None)` above.
        unsafe {
            let _ = ReleaseDC(None, self.0);
        }
    }
}

/// RAII wrapper for a memory DC created via `CreateCompatibleDC`.
struct MemoryDc(HDC);

impl MemoryDc {
    fn create(compatible_with: HDC) -> Result<Self> {
        // SAFETY: `compatible_with` is a live display DC.
        let hdc = unsafe { CreateCompatibleDC(Some(compatible_with)) };
        if hdc.is_invalid() {
            return Err(AppError::last_win32("CreateCompatibleDC"));
        }
        Ok(Self(hdc))
    }
}

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: Balances `CreateCompatibleDC` above; any selected bitmap is restored first.
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

/// RAII wrapper for a GDI `HBITMAP` created via `CreateDIBSection`.
struct DibBitmap(HBITMAP);

impl Drop for DibBitmap {
    fn drop(&mut self) {
        // SAFETY: Balances `CreateDIBSection`; must be dropped after restoring previous selection.
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.0.0));
        }
    }
}

/// RAII guard restoring the previously selected GDI object into a memory DC.
struct SelectedObject {
    hdc: HDC,
    previous: HGDIOBJ,
}

impl SelectedObject {
    fn select(hdc: HDC, obj: HGDIOBJ) -> Result<Self> {
        // SAFETY: `hdc` and `obj` are valid GDI handles of compatible types.
        let previous = unsafe { SelectObject(hdc, obj) };
        if previous.is_invalid() {
            return Err(AppError::last_win32("SelectObject"));
        }
        Ok(Self { hdc, previous })
    }
}

impl Drop for SelectedObject {
    fn drop(&mut self) {
        // SAFETY: Restores the original GDI object before deleting the temporary bitmap or DC.
        unsafe {
            let _ = SelectObject(self.hdc, self.previous);
        }
    }
}

/// Returns the bounding rectangle of the entire virtual desktop in physical pixels
/// (Per-Monitor-V2 aware). Supports negative monitor origins.
pub fn virtual_desktop_rect() -> Result<RectPx> {
    // SAFETY: `GetSystemMetrics` has no preconditions.
    let (x, y, w, h) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    if w <= 0 || h <= 0 {
        return Err(AppError::message(
            "virtual_desktop_rect",
            format!("invalid virtual desktop dimensions: {w}x{h}"),
        ));
    }

    Ok(RectPx::new(x, y, w as u32, h as u32))
}

/// Captures the entire virtual desktop using GDI `BitBlt(SRCCOPY | CAPTUREBLT)` into a top-down
/// 32bpp BGRA8 premultiplied sRGB `Bitmap`.
pub fn capture_virtual_desktop(options: CaptureOptions) -> Result<CaptureOutput> {
    let region = virtual_desktop_rect()?;
    capture_rect(region, options)
}

/// Captures a specific physical-pixel rectangle from the virtual desktop via GDI.
pub fn capture_rect(region: RectPx, options: CaptureOptions) -> Result<CaptureOutput> {
    if region.is_empty() {
        return Err(AppError::message(
            "gdi::capture_rect",
            "capture region must be non-empty",
        ));
    }

    let mut bitmap = Bitmap::new(region.width, region.height)?;
    if region.right() > i64::from(i32::MAX) || region.bottom() > i64::from(i32::MAX) {
        return Err(AppError::message(
            "gdi::capture_rect",
            "capture coordinates overflow",
        ));
    }
    let cursor = if options.include_cursor {
        cursor::query_visible_cursor()?
    } else {
        None
    };
    const TILE: u32 = 4096;
    for y in (0..region.height).step_by(TILE as usize) {
        for x in (0..region.width).step_by(TILE as usize) {
            let tile = RectPx::new(
                region.x + x as i32,
                region.y + y as i32,
                TILE.min(region.width - x),
                TILE.min(region.height - y),
            );
            capture_tile(tile, &mut bitmap, x, y, cursor)?;
        }
    }
    log_debug!(
        "GDI captured {}x{} px at ({}, {})",
        region.width,
        region.height,
        region.x,
        region.y
    );
    Ok(CaptureOutput {
        bitmap,
        origin_x: region.x,
        origin_y: region.y,
        backend: CaptureBackend::Gdi,
        cursor_composited: cursor.is_some(),
    })
}

fn capture_tile(
    region: RectPx,
    bitmap: &mut Bitmap,
    dst_x: u32,
    dst_y: u32,
    cursor: Option<(
        windows::Win32::UI::WindowsAndMessaging::HCURSOR,
        cursor::CursorMeta,
    )>,
) -> Result<()> {
    let stride = (region.width as usize)
        .checked_mul(BYTES_PER_PIXEL)
        .ok_or_else(|| AppError::message("gdi::capture_rect", "row stride overflow"))?;
    let total_bytes = stride
        .checked_mul(region.height as usize)
        .ok_or_else(|| AppError::message("gdi::capture_rect", "buffer size overflow"))?;

    let screen_dc = ScreenDc::acquire()?;
    let mem_dc = MemoryDc::create(screen_dc.0)?;

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: i32::try_from(region.width).map_err(|_| {
                AppError::message("gdi::capture_rect", "region width exceeds i32::MAX")
            })?,
            // Negative height requests a top-down DIB matching canonical `Bitmap` orientation.
            biHeight: -i32::try_from(region.height).map_err(|_| {
                AppError::message("gdi::capture_rect", "region height exceeds i32::MAX")
            })?,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut core::ffi::c_void = ptr::null_mut();
    // SAFETY: `mem_dc` is valid, `bmi` describes a top-down 32bpp uncompressed DIB, and `bits_ptr`
    // receives the backing pixel buffer pointer owned by the returned `HBITMAP`.
    let dib =
        unsafe { CreateDIBSection(Some(mem_dc.0), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) }
            .map_err(|e| AppError::win32("CreateDIBSection", e))?;
    let dib = DibBitmap(dib);

    if bits_ptr.is_null() {
        return Err(AppError::message(
            "gdi::capture_rect",
            "CreateDIBSection succeeded with null pixel pointer",
        ));
    }

    // `selected` MUST drop before `dib` and `mem_dc` (reverse declaration order enforces this).
    let _selected = SelectedObject::select(mem_dc.0, HGDIOBJ(dib.0.0))?;

    // SAFETY: Source and destination DCs are valid; `CAPTUREBLT` includes layered windows.
    unsafe {
        BitBlt(
            mem_dc.0,
            0,
            0,
            region.width as i32,
            region.height as i32,
            Some(screen_dc.0),
            region.x,
            region.y,
            SRCCOPY | CAPTUREBLT,
        )
    }
    .map_err(|e| AppError::win32("BitBlt(SRCCOPY | CAPTUREBLT)", e))?;

    if let Some((handle, meta)) = cursor {
        cursor::composite_cursor_snapshot(mem_dc.0, region, handle, meta)?;
    }

    // Flush queued GDI operations before reading directly from the DIB backing memory.
    // SAFETY: `GdiFlush` ensures `BitBlt` and `DrawIconEx` writes are visible in `bits_ptr`.
    let _ = unsafe { GdiFlush() };

    // SAFETY: `bits_ptr` points to `total_bytes` valid, initialized bytes owned by `dib`, which
    // outlives this slice.
    let src_slice = unsafe { std::slice::from_raw_parts(bits_ptr.cast::<u8>(), total_bytes) };
    for (y, row) in src_slice.chunks_exact(stride).enumerate() {
        let start = dst_x as usize * BYTES_PER_PIXEL;
        let dst = &mut bitmap.row_mut(dst_y + y as u32)[start..start + stride];
        dst.copy_from_slice(row);
        for pixel in dst.chunks_exact_mut(BYTES_PER_PIXEL) {
            pixel[3] = 255;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_non_empty_virtual_desktop_rect() {
        let rect = virtual_desktop_rect().expect("virtual desktop rect");
        assert!(rect.width > 0);
        assert!(rect.height > 0);
    }

    #[test]
    fn captures_real_desktop_with_valid_canonical_bitmap() {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };

        // Cargo's test runner lacks the app's embedded PMv2 manifest; opt this thread into PMv2
        // to verify true physical-pixel desktop capture dimensions match WGC.
        struct DpiGuard(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT);
        impl Drop for DpiGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = SetThreadDpiAwarenessContext(self.0);
                }
            }
        }
        let _dpi_guard = DpiGuard(unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        });

        let out = capture_virtual_desktop(CaptureOptions {
            include_cursor: true,
        })
        .expect("GDI desktop capture");

        assert_eq!(out.backend, CaptureBackend::Gdi);
        assert_eq!(out.bitmap.stride(), out.bitmap.width() as usize * 4);
        assert!(out.bitmap.is_fully_opaque());
        out.bitmap.validate().expect("valid canonical bitmap");

        let no_cursor = capture_rect(
            RectPx::new(out.origin_x, out.origin_y, 64, 64),
            CaptureOptions {
                include_cursor: false,
            },
        )
        .expect("GDI capture without cursor");
        assert!(!no_cursor.cursor_composited);
        assert!(no_cursor.bitmap.is_fully_opaque());

        // Verify capture contains non-trivial desktop content (at least two distinct colors).
        let first = &out.bitmap.row(0)[..4];
        let mut saw_different = false;
        for y in (0..out.bitmap.height()).step_by(16) {
            for px in out.bitmap.row(y).chunks_exact(4).step_by(16) {
                if px != first {
                    saw_different = true;
                    break;
                }
            }
            if saw_different {
                break;
            }
        }
        assert!(
            saw_different,
            "captured desktop image was completely uniform"
        );
        println!(
            "GDI desktop capture: {}x{} px origin=({}, {}) stride={} format={:?} cursor_composited={}",
            out.bitmap.width(),
            out.bitmap.height(),
            out.origin_x,
            out.origin_y,
            out.bitmap.stride(),
            out.bitmap.format(),
            out.cursor_composited
        );

        // Optional diagnostic dump when running verification (no side effects in normal tests).
        if let Ok(dump_path) = std::env::var("SNIPPING_TOOL_DUMP_BMP")
            && !dump_path.is_empty()
        {
            write_top_down_bmp(&dump_path, &out.bitmap).expect("write diagnostic BMP");
        }
    }

    fn write_top_down_bmp(path: &str, bitmap: &Bitmap) -> std::io::Result<()> {
        use std::io::Write;
        let pixel_bytes = bitmap.pixels().len() as u32;
        let file_size = 14u32 + 40u32 + pixel_bytes;
        let mut f = std::fs::File::create(path)?;
        // BITMAPFILEHEADER (14 bytes)
        f.write_all(b"BM")?;
        f.write_all(&file_size.to_le_bytes())?;
        f.write_all(&0u16.to_le_bytes())?;
        f.write_all(&0u16.to_le_bytes())?;
        f.write_all(&54u32.to_le_bytes())?;
        // BITMAPINFOHEADER (40 bytes, negative height = top-down 32bpp BGRA)
        f.write_all(&40u32.to_le_bytes())?;
        f.write_all(&bitmap.width().to_le_bytes())?;
        f.write_all(&(-(bitmap.height() as i32)).to_le_bytes())?;
        f.write_all(&1u16.to_le_bytes())?;
        f.write_all(&32u16.to_le_bytes())?;
        f.write_all(&0u32.to_le_bytes())?;
        f.write_all(&pixel_bytes.to_le_bytes())?;
        f.write_all(&0u32.to_le_bytes())?;
        f.write_all(&0u32.to_le_bytes())?;
        f.write_all(&0u32.to_le_bytes())?;
        f.write_all(&0u32.to_le_bytes())?;
        f.write_all(bitmap.pixels())?;
        Ok(())
    }

    #[test]
    fn rejects_empty_capture_region() {
        assert!(
            capture_rect(
                RectPx::new(0, 0, 0, 100),
                CaptureOptions {
                    include_cursor: false
                }
            )
            .is_err()
        );
    }
}
