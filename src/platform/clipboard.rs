//! Clipboard publication on the window thread. PNG retains transparency and DIB supports older apps.
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::core::PCWSTR;

use crate::error::{AppError, Result};
use crate::image::Bitmap;

struct Global(HGLOBAL);
impl Global {
    fn from_bytes(bytes: &[u8]) -> Result<Self> {
        // SAFETY: A movable allocation is locked only while copying the supplied bytes.
        unsafe {
            let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len())
                .map_err(|e| AppError::win32("clipboard allocation", e))?;
            let ptr = GlobalLock(handle);
            if ptr.is_null() {
                let err = AppError::last_win32("clipboard lock");
                let _ = GlobalFree(Some(handle));
                return Err(err);
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast(), bytes.len());
            // A zero return also means the final lock was successfully released.
            let _ = GlobalUnlock(handle);
            Ok(Self(handle))
        }
    }
    fn transfer(mut self, format: u32) -> Result<()> {
        // SAFETY: The unlocked movable allocation is transferred to the clipboard on success.
        unsafe {
            SetClipboardData(format, Some(HANDLE(self.0.0)))
                .map_err(|e| AppError::win32("SetClipboardData", e))?;
        }
        self.0 = HGLOBAL::default();
        Ok(())
    }
}
impl Drop for Global {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Only allocations not transferred to the clipboard are freed here.
            unsafe {
                let _ = GlobalFree(Some(self.0));
            }
        }
    }
}
struct ClipboardGuard;
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: Balanced with a successful OpenClipboard on this thread.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn dib(bitmap: &Bitmap) -> Result<Vec<u8>> {
    let width = bitmap.width() as usize;
    let height = bitmap.height() as usize;
    let stride = width
        .checked_mul(3)
        .and_then(|n| n.checked_add(3))
        .map(|n| n & !3)
        .ok_or_else(|| AppError::message("clipboard DIB", "stride overflow"))?;
    let size = stride
        .checked_mul(height)
        .and_then(|n| n.checked_add(40))
        .ok_or_else(|| AppError::message("clipboard DIB", "size overflow"))?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|e| AppError::message("clipboard DIB", e.to_string()))?;
    bytes.resize(size, 0);
    bytes[0..4].copy_from_slice(&40u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&bitmap.width().to_le_bytes());
    bytes[8..12].copy_from_slice(&bitmap.height().to_le_bytes());
    bytes[12..14].copy_from_slice(&1u16.to_le_bytes());
    bytes[14..16].copy_from_slice(&24u16.to_le_bytes());
    for y in 0..height {
        let dest = 40 + (height - 1 - y) * stride;
        for (x, pixel) in bitmap.row(y as u32).chunks_exact(4).enumerate() {
            let white = 255 - pixel[3];
            for c in 0..3 {
                bytes[dest + x * 3 + c] = pixel[c].saturating_add(white);
            }
        }
    }
    Ok(bytes)
}

pub fn publish(hwnd: HWND, bitmap: &Bitmap, png: &[u8]) -> Result<()> {
    let dib = Global::from_bytes(&dib(bitmap)?)?;
    let png = Global::from_bytes(png)?;
    let name: Vec<u16> = "PNG".encode_utf16().chain(Some(0)).collect();
    // SAFETY: The format name is NUL-terminated and the owner window is live.
    unsafe {
        let format = RegisterClipboardFormatW(PCWSTR(name.as_ptr()));
        if format == 0 {
            return Err(AppError::last_win32("register PNG clipboard format"));
        }
        OpenClipboard(Some(hwnd)).map_err(|e| AppError::win32("open clipboard", e))?;
        let _guard = ClipboardGuard;
        EmptyClipboard().map_err(|e| AppError::win32("empty clipboard", e))?;
        dib.transfer(8)?; // CF_DIB
        png.transfer(format)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dib_is_bottom_up_and_padded() {
        let mut bitmap = Bitmap::new(1, 2).unwrap();
        bitmap.row_mut(0).copy_from_slice(&[1, 2, 3, 255]);
        bitmap.row_mut(1).copy_from_slice(&[4, 5, 6, 255]);
        let data = dib(&bitmap).unwrap();
        assert_eq!(&data[40..], &[4, 5, 6, 0, 1, 2, 3, 0]);
    }
}
