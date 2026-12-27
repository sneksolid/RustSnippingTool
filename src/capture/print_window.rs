//! Strictly best-effort `PrintWindow(PW_RENDERFULLCONTENT)` fallback, isolated off the UI thread.
//!
//! Never used as a primary capture backend. Offers no content guarantee and may hang on
//! unresponsive target windows, so it runs behind a responsiveness check and worker timeout.

use std::ptr;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsIconic, IsWindow, PW_RENDERFULLCONTENT, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW,
    WM_NULL,
};

use crate::capture::windows_enum::{window_outer_bounds, window_visible_bounds};
use crate::capture::{CaptureBackend, CaptureOptions, CaptureOutput, cursor};
use crate::error::{AppError, Result};
use crate::image::{BYTES_PER_PIXEL, Bitmap, RectPx};
use crate::log_warn;

/// Default timeout for checking whether a target window responds to messages.
pub const DEFAULT_RESPONSIVE_TIMEOUT_MS: u32 = 1000;
/// Default wall-clock timeout waiting for the off-UI-thread `PrintWindow` worker.
pub const DEFAULT_CAPTURE_TIMEOUT: Duration = Duration::from_secs(3);

/// Returns `true` if `hwnd` responds to `WM_NULL` within `timeout_ms`.
pub fn is_window_responsive(hwnd: HWND, timeout_ms: u32) -> bool {
    let mut result: usize = 0;
    // SAFETY: `WM_NULL` is a side-effect-free liveness ping; `SMTO_ABORTIFHUNG` prevents blocking
    // indefinitely on hung windows.
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            timeout_ms,
            Some(&mut result),
        )
    };
    sent.0 != 0
}

/// Captures a single window via `PrintWindow(PW_RENDERFULLCONTENT)` on a worker thread with a
/// responsiveness check and timeout.
pub fn capture_window_best_effort(hwnd: HWND, options: CaptureOptions) -> Result<CaptureOutput> {
    capture_window_best_effort_with_timeout(
        hwnd,
        options,
        DEFAULT_RESPONSIVE_TIMEOUT_MS,
        DEFAULT_CAPTURE_TIMEOUT,
    )
}

/// Same as `capture_window_best_effort` with explicit responsiveness and worker timeouts.
pub fn capture_window_best_effort_with_timeout(
    hwnd: HWND,
    options: CaptureOptions,
    responsive_timeout_ms: u32,
    capture_timeout: Duration,
) -> Result<CaptureOutput> {
    let _dpi = crate::platform::display::DpiContext::per_monitor_v2()?;
    // SAFETY: Basic window handle validity checks.
    unsafe {
        if hwnd.0.is_null() || !IsWindow(Some(hwnd)).as_bool() {
            return Err(AppError::message(
                "print_window",
                "target window handle is invalid",
            ));
        }
        if IsIconic(hwnd).as_bool() {
            return Err(AppError::message(
                "print_window",
                "cannot capture a minimized window",
            ));
        }
    }

    if !is_window_responsive(hwnd, responsive_timeout_ms) {
        return Err(AppError::message(
            "print_window",
            format!("target window unresponsive (WM_NULL timeout after {responsive_timeout_ms}ms)"),
        ));
    }

    let hwnd_raw = hwnd.0 as usize;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let target = HWND(hwnd_raw as *mut core::ffi::c_void);
        let result = crate::platform::display::DpiContext::per_monitor_v2()
            .and_then(|_dpi| print_window_sync(target, options));
        let _ = tx.send(result);
    });

    match rx.recv_timeout(capture_timeout) {
        Ok(res) => res,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            log_warn!("PrintWindow worker timed out after {capture_timeout:?}");
            Err(AppError::message(
                "print_window",
                format!(
                    "PrintWindow timed out after {}ms",
                    capture_timeout.as_millis()
                ),
            ))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(AppError::message(
            "print_window",
            "PrintWindow worker terminated unexpectedly",
        )),
    }
}

/// Computes the crop rectangle to strip invisible DWM frame/shadow margins from a `GetWindowRect`
/// capture, clamped safely to `(outer.width, outer.height)`.
fn visible_crop_inside_outer(outer: RectPx, visible: RectPx) -> Option<RectPx> {
    let left = (visible.x - outer.x).max(0) as u32;
    let top = (visible.y - outer.y).max(0) as u32;
    if left >= outer.width || top >= outer.height {
        return None;
    }
    let width = visible.width.min(outer.width - left);
    let height = visible.height.min(outer.height - top);
    if width == 0 || height == 0 {
        return None;
    }
    if left == 0 && top == 0 && width == outer.width && height == outer.height {
        return None;
    }
    Some(RectPx::new(left as i32, top as i32, width, height))
}

struct ScreenDc(HDC);
impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: Balances `GetDC(None)`.
        unsafe {
            let _ = ReleaseDC(None, self.0);
        }
    }
}

struct MemoryDc(HDC);
impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: Balances `CreateCompatibleDC`.
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

struct DibBitmap(HBITMAP);
impl Drop for DibBitmap {
    fn drop(&mut self) {
        // SAFETY: Balances `CreateDIBSection` after restoring previous selection.
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.0.0));
        }
    }
}

struct SelectedObject {
    hdc: HDC,
    previous: HGDIOBJ,
}
impl Drop for SelectedObject {
    fn drop(&mut self) {
        // SAFETY: Restores previous GDI selection before deleting temporary bitmap/DC.
        unsafe {
            let _ = SelectObject(self.hdc, self.previous);
        }
    }
}

struct ThreadDpiGuard(DPI_AWARENESS_CONTEXT);
impl Drop for ThreadDpiGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Restores the thread's previous DPI awareness context on exit.
            unsafe {
                let _ = SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}

fn print_window_sync(hwnd: HWND, options: CaptureOptions) -> Result<CaptureOutput> {
    // Ensure physical-pixel bounds/DIB dimensions even if called from a non-PMv2 test host.
    // SAFETY: Windows 10 1703+ API; harmless no-op when process manifest is already PMv2.
    let _dpi_guard = ThreadDpiGuard(unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
    });

    let outer = window_outer_bounds(hwnd)?;
    Bitmap::validate_dimensions(outer.width, outer.height)?;
    let visible = window_visible_bounds(hwnd).unwrap_or(outer);

    let stride = (outer.width as usize)
        .checked_mul(BYTES_PER_PIXEL)
        .ok_or_else(|| AppError::message("print_window", "row stride overflow"))?;
    let total_bytes = stride
        .checked_mul(outer.height as usize)
        .ok_or_else(|| AppError::message("print_window", "buffer size overflow"))?;

    // SAFETY: Acquire display DC for compatible memory DC creation.
    let raw_screen_dc = unsafe { GetDC(None) };
    if raw_screen_dc.is_invalid() {
        return Err(AppError::last_win32("GetDC(None)"));
    }
    let screen_dc = ScreenDc(raw_screen_dc);

    // SAFETY: `screen_dc` is live.
    let raw_mem_dc = unsafe { CreateCompatibleDC(Some(screen_dc.0)) };
    if raw_mem_dc.is_invalid() {
        return Err(AppError::last_win32("CreateCompatibleDC"));
    }
    let mem_dc = MemoryDc(raw_mem_dc);

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: i32::try_from(outer.width)
                .map_err(|_| AppError::message("print_window", "window width exceeds i32::MAX"))?,
            // Negative height creates a top-down 32bpp DIB matching canonical `Bitmap`.
            biHeight: -i32::try_from(outer.height)
                .map_err(|_| AppError::message("print_window", "window height exceeds i32::MAX"))?,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut core::ffi::c_void = ptr::null_mut();
    // SAFETY: Valid memory DC and top-down 32bpp DIB descriptor.
    let dib =
        unsafe { CreateDIBSection(Some(mem_dc.0), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) }
            .map_err(|e| AppError::win32("CreateDIBSection", e))?;
    let dib = DibBitmap(dib);

    if bits_ptr.is_null() {
        return Err(AppError::message(
            "print_window",
            "CreateDIBSection returned null pixel pointer",
        ));
    }

    // SAFETY: Valid DC and DIB handles; restored automatically before `dib`/`mem_dc` drop.
    let prev = unsafe { SelectObject(mem_dc.0, HGDIOBJ(dib.0.0)) };
    if prev.is_invalid() {
        return Err(AppError::last_win32("SelectObject"));
    }
    let _selected = SelectedObject {
        hdc: mem_dc.0,
        previous: prev,
    };

    // SAFETY: `hwnd` passed liveness/responsiveness checks; running off UI thread.
    let ok = unsafe { PrintWindow(hwnd, mem_dc.0, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)) };
    if !ok.as_bool() {
        return Err(AppError::message(
            "PrintWindow(PW_RENDERFULLCONTENT)",
            "PrintWindow returned FALSE",
        ));
    }

    let cursor_composited = if options.include_cursor {
        cursor::composite_cursor(mem_dc.0, outer)?
    } else {
        false
    };

    // SAFETY: Ensure GDI writes to the DIB section are visible before reading pixels.
    let _ = unsafe { GdiFlush() };

    // SAFETY: `bits_ptr` holds `total_bytes` valid bytes owned by `dib`.
    let src_slice = unsafe { std::slice::from_raw_parts(bits_ptr.cast::<u8>(), total_bytes) };
    let crop = visible_crop_inside_outer(outer, visible).unwrap_or(RectPx::new(
        0,
        0,
        outer.width,
        outer.height,
    ));
    let offset = crop.y as usize * stride + crop.x as usize * 4;
    let mut bitmap = Bitmap::from_raw_rows(crop.width, crop.height, stride, &src_slice[offset..])?;
    bitmap.force_opaque_alpha();
    let (origin_x, origin_y) = (outer.x + crop.x, outer.y + crop.y);

    Ok(CaptureOutput {
        bitmap,
        origin_x,
        origin_y,
        backend: CaptureBackend::PrintWindowFallback,
        cursor_composited,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_dwm_visible_crop_inside_outer_rect() {
        let outer = RectPx::new(100, 100, 918, 597);
        let visible = RectPx::new(109, 100, 900, 588);
        assert_eq!(
            visible_crop_inside_outer(outer, visible),
            Some(RectPx::new(9, 0, 900, 588))
        );
        assert_eq!(visible_crop_inside_outer(outer, outer), None);
    }

    #[test]
    fn rejects_invalid_window_handle() {
        let err = capture_window_best_effort(
            HWND::default(),
            CaptureOptions {
                include_cursor: false,
            },
        );
        assert!(err.is_err());
    }
}
