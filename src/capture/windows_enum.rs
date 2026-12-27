//! Top-level window enumeration, filtering, DWM frame bounds, and z-order hit-testing.

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetShellWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    IsIconic, IsWindow, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use crate::error::{AppError, Result};
use crate::image::RectPx;

/// Metadata for a top-level window eligible for single-window capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowTarget {
    pub hwnd: HWND,
    pub title: String,
    pub bounds_px: RectPx,
    pub z_order: usize,
}

/// Returns the visible bounds of `hwnd` in physical pixels, preferring
/// `DWMWA_EXTENDED_FRAME_BOUNDS` over `GetWindowRect` to exclude invisible resize borders.
pub fn window_visible_bounds(hwnd: HWND) -> Result<RectPx> {
    let mut rect = RECT::default();
    // SAFETY: `hwnd` is queried and `rect` matches `size_of::<RECT>()`.
    let dwm_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    }
    .is_ok();

    if !dwm_ok {
        // SAFETY: `hwnd` is queried and `rect` is writable.
        unsafe { GetWindowRect(hwnd, &mut rect) }
            .map_err(|e| AppError::win32("GetWindowRect", e))?;
    }

    rect_to_px(rect)
}

/// Returns the raw `GetWindowRect` bounds (including DWM shadow/resize borders).
pub fn window_outer_bounds(hwnd: HWND) -> Result<RectPx> {
    let mut rect = RECT::default();
    // SAFETY: `hwnd` is queried and `rect` is writable.
    unsafe { GetWindowRect(hwnd, &mut rect) }.map_err(|e| AppError::win32("GetWindowRect", e))?;
    rect_to_px(rect)
}

/// Returns `true` if `hwnd` is visible, uncloaked, non-minimized, non-tool, and non-excluded.
pub fn is_window_capturable(hwnd: HWND, exclude_hwnds: &[HWND]) -> bool {
    if hwnd.0.is_null() || exclude_hwnds.contains(&hwnd) {
        return false;
    }

    // SAFETY: Win32 window state queries on a candidate top-level handle.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool()
            || hwnd == GetShellWindow()
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
        {
            return false;
        }

        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return false;
        }

        if is_window_cloaked(hwnd) {
            return false;
        }
    }

    window_visible_bounds(hwnd).is_ok_and(|r| !r.is_empty())
}

/// Enumerates capturable top-level windows in z-order (front-most first).
pub fn enumerate_capturable_windows(exclude_hwnds: &[HWND]) -> Result<Vec<WindowTarget>> {
    struct EnumContext<'a> {
        exclude_hwnds: &'a [HWND],
        targets: Vec<WindowTarget>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to our stack-local `EnumContext` alive for `EnumWindows`.
        let ctx = unsafe { &mut *(lparam.0 as *mut EnumContext<'_>) };
        if is_window_capturable(hwnd, ctx.exclude_hwnds)
            && let Ok(bounds_px) = window_visible_bounds(hwnd)
        {
            let title = read_window_title(hwnd);
            let z_order = ctx.targets.len();
            ctx.targets.push(WindowTarget {
                hwnd,
                title,
                bounds_px,
                z_order,
            });
        }
        BOOL(1)
    }

    let mut ctx = EnumContext {
        exclude_hwnds,
        targets: Vec::new(),
    };

    // SAFETY: `enum_proc` and `ctx` remain valid for the synchronous `EnumWindows` call.
    unsafe {
        EnumWindows(
            Some(enum_proc),
            LPARAM((&mut ctx as *mut EnumContext<'_>) as isize),
        )
    }
    .map_err(|e| AppError::win32("EnumWindows", e))?;

    Ok(ctx.targets)
}

/// Returns the front-most capturable top-level window containing physical-pixel point `(x, y)`.
pub fn hit_test_window_at(x: i32, y: i32, exclude_hwnds: &[HWND]) -> Result<Option<WindowTarget>> {
    let windows = enumerate_capturable_windows(exclude_hwnds)?;
    Ok(windows
        .into_iter()
        .find(|win| rect_contains(win.bounds_px, x, y)))
}

fn rect_to_px(rect: RECT) -> Result<RectPx> {
    let width = rect.right.saturating_sub(rect.left);
    let height = rect.bottom.saturating_sub(rect.top);
    if width <= 0 || height <= 0 {
        return Err(AppError::message(
            "windows_enum",
            format!(
                "empty window rect ({}, {}) {}x{}",
                rect.left, rect.top, width, height
            ),
        ));
    }
    Ok(RectPx::new(
        rect.left,
        rect.top,
        width as u32,
        height as u32,
    ))
}

fn rect_contains(rect: RectPx, x: i32, y: i32) -> bool {
    let xi = x as i64;
    let yi = y as i64;
    xi >= rect.x as i64 && xi < rect.right() && yi >= rect.y as i64 && yi < rect.bottom()
}

unsafe fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    // SAFETY: Caller passes a valid HWND; `cloaked` matches `size_of::<u32>()`.
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    };
    hr.is_ok() && cloaked != 0
}

fn read_window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: `hwnd` is a candidate window and `buf` is valid writable storage.
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_rect_containment_including_negative_coords() {
        let r = RectPx::new(-1920, -100, 1920, 1080);
        assert!(rect_contains(r, -1920, -100));
        assert!(rect_contains(r, -1, 500));
        assert!(!rect_contains(r, 0, 500));
        assert!(!rect_contains(r, -500, 980));
    }

    #[test]
    fn enumerates_live_top_level_windows_in_z_order() {
        let windows = enumerate_capturable_windows(&[]).expect("enumerate windows");
        for (idx, w) in windows.iter().enumerate() {
            assert_eq!(w.z_order, idx);
            assert!(!w.bounds_px.is_empty());
        }
        println!("enumerated {} capturable top-level windows", windows.len());
    }
}
