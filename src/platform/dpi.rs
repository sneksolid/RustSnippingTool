//! DPI helpers (Per-Monitor-V2 aware on Windows 10 1703+).

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{WINDOW_EX_STYLE, WINDOW_STYLE};

use crate::error::{AppError, Result};

pub const DEFAULT_DPI: u32 = 96;

/// Physical-pixel dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SizePx {
    pub width: u32,
    pub height: u32,
}

impl SizePx {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// Returns the system DPI, falling back to 96 if the OS returns 0.
pub fn system_dpi() -> u32 {
    // SAFETY: `GetDpiForSystem` has no preconditions on Windows 10 1607+.
    let dpi = unsafe { GetDpiForSystem() };
    if dpi == 0 { DEFAULT_DPI } else { dpi }
}

/// Returns the DPI for the given window, falling back to `system_dpi()` if unavailable.
pub fn window_dpi(hwnd: HWND) -> u32 {
    // SAFETY: Caller passes a valid HWND; Win32 returns 0 for invalid handles.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { system_dpi() } else { dpi }
}

/// Converts device-independent pixels (DIPs) to rounded physical pixels for `dpi`.
pub fn dip_to_px(dip: i32, dpi: u32) -> i32 {
    let scale_dpi = if dpi == 0 { DEFAULT_DPI } else { dpi };
    let sign = if dip < 0 { -1_i64 } else { 1_i64 };
    let abs_dip = i64::from(dip).abs();
    let num = abs_dip * i64::from(scale_dpi) + i64::from(DEFAULT_DPI / 2);
    (sign * (num / i64::from(DEFAULT_DPI))) as i32
}

/// Converts physical pixels to floating-point DIPs for `dpi`.
pub fn px_to_dip_f32(px: i32, dpi: u32) -> f32 {
    let scale_dpi = if dpi == 0 { DEFAULT_DPI } else { dpi };
    px as f32 * DEFAULT_DPI as f32 / scale_dpi as f32
}

/// Returns the DPI scale factor relative to 96 DPI (e.g., 1.25 for 120 DPI).
pub fn dpi_scale(dpi: u32) -> f32 {
    let scale_dpi = if dpi == 0 { DEFAULT_DPI } else { dpi };
    scale_dpi as f32 / DEFAULT_DPI as f32
}

/// Computes the outer window size in physical pixels required to host a client area of
/// `(client_width_px, client_height_px)` with the given window styles and DPI.
pub fn outer_size_for_client_px(
    client_width_px: i32,
    client_height_px: i32,
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
    dpi: u32,
) -> Result<SizePx> {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: client_width_px.max(0),
        bottom: client_height_px.max(0),
    };
    let effective_dpi = if dpi == 0 { DEFAULT_DPI } else { dpi };

    // SAFETY: `rect` is a valid mutable `RECT` and `AdjustWindowRectExForDpi` is available on
    // Windows 10 1607+ (hard target is 22H2 build 19045).
    unsafe { AdjustWindowRectExForDpi(&mut rect, style, false, ex_style, effective_dpi) }
        .map_err(|e| AppError::win32("AdjustWindowRectExForDpi", e))?;

    Ok(SizePx::new(
        (rect.right - rect.left).max(0) as u32,
        (rect.bottom - rect.top).max(0) as u32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_dips_at_common_scales() {
        assert_eq!(dip_to_px(100, 96), 100);
        assert_eq!(dip_to_px(100, 120), 125);
        assert_eq!(dip_to_px(100, 144), 150);
        assert_eq!(dip_to_px(720, 120), 900);
        assert_eq!(dip_to_px(100, 0), 100);
        assert_eq!(dip_to_px(-100, 120), -125);
    }

    #[test]
    fn computes_scale_factor() {
        assert!((dpi_scale(96) - 1.0).abs() < f32::EPSILON);
        assert!((dpi_scale(120) - 1.25).abs() < f32::EPSILON);
        assert!((dpi_scale(0) - 1.0).abs() < f32::EPSILON);
    }
}
