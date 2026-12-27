//! Physical monitor layout and per-monitor DPI snapshots for capture.
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
    SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{BOOL, w};

use crate::error::{AppError, Result};
use crate::image::RectPx;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRect {
    pub bounds_px: RectPx,
    pub dpi: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayLayout {
    pub bounds: RectPx,
    pub monitors: Vec<MonitorRect>,
}

impl DisplayLayout {
    pub fn validate_unchanged(&self, after: &Self) -> Result<()> {
        if self != after {
            return Err(AppError::message(
                "display layout",
                "display layout or DPI changed; take a new screenshot",
            ));
        }
        Ok(())
    }

    /// Canonical order makes comparisons independent of enumeration order.
    pub fn from_monitors(mut monitors: Vec<MonitorRect>) -> Result<Self> {
        if monitors.is_empty()
            || monitors
                .iter()
                .any(|m| m.bounds_px.is_empty() || m.dpi == 0)
        {
            return Err(AppError::message(
                "display layout",
                "missing or invalid monitors",
            ));
        }
        monitors.sort_unstable_by_key(|m| {
            (
                m.bounds_px.x,
                m.bounds_px.y,
                m.bounds_px.width,
                m.bounds_px.height,
                m.dpi,
            )
        });
        let left = monitors
            .iter()
            .map(|m| i64::from(m.bounds_px.x))
            .min()
            .unwrap();
        let top = monitors
            .iter()
            .map(|m| i64::from(m.bounds_px.y))
            .min()
            .unwrap();
        let right = monitors.iter().map(|m| m.bounds_px.right()).max().unwrap();
        let bottom = monitors.iter().map(|m| m.bounds_px.bottom()).max().unwrap();
        if right > i64::from(i32::MAX)
            || bottom > i64::from(i32::MAX)
            || right - left > i64::from(i32::MAX)
            || bottom - top > i64::from(i32::MAX)
        {
            return Err(AppError::message(
                "display layout",
                "virtual desktop exceeds signed pixel coordinates",
            ));
        }
        Ok(Self {
            bounds: RectPx::new(
                left as i32,
                top as i32,
                (right - left) as u32,
                (bottom - top) as u32,
            ),
            monitors,
        })
    }
}

pub(crate) struct DpiContext(DPI_AWARENESS_CONTEXT);
impl DpiContext {
    pub(crate) fn per_monitor_v2() -> Result<Self> {
        // SAFETY: The previous context is restored by the guard.
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if previous.is_invalid() {
            return Err(AppError::last_win32("SetThreadDpiAwarenessContext"));
        }
        Ok(Self(previous))
    }
}
impl Drop for DpiContext {
    fn drop(&mut self) {
        // SAFETY: Restore the previous context on the same thread.
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

/// Enumerate in physical pixels even when called from a worker with a different context.
pub fn current_layout() -> Result<DisplayLayout> {
    let _guard = DpiContext::per_monitor_v2()?;
    struct Enumeration {
        rects: Vec<RectPx>,
        failed: bool,
    }
    unsafe extern "system" fn visit(
        monitor: HMONITOR,
        _: HDC,
        _: *mut windows::Win32::Foundation::RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: EnumDisplayMonitors invokes this synchronously with our stack data.
        let state = unsafe { &mut *(data.0 as *mut Enumeration) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            state.failed = true;
            return BOOL(0);
        }
        let r = info.rcMonitor;
        let w = i64::from(r.right) - i64::from(r.left);
        let h = i64::from(r.bottom) - i64::from(r.top);
        if w <= 0 || h <= 0 || w > i64::from(i32::MAX) || h > i64::from(i32::MAX) {
            state.failed = true;
            return BOOL(0);
        }
        state
            .rects
            .push(RectPx::new(r.left, r.top, w as u32, h as u32));
        BOOL(1)
    }
    let mut state = Enumeration {
        rects: Vec::new(),
        failed: false,
    };
    // SAFETY: The callback and its data remain valid throughout enumeration.
    let ok = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(visit),
            LPARAM((&mut state as *mut Enumeration) as isize),
        )
    };
    if !ok.as_bool() || state.failed {
        return Err(AppError::last_win32("EnumDisplayMonitors"));
    }
    let mut monitors = Vec::with_capacity(state.rects.len());
    for bounds_px in state.rects {
        monitors.push(MonitorRect {
            bounds_px,
            dpi: dpi_at_monitor(bounds_px)?,
        });
    }
    DisplayLayout::from_monitors(monitors)
}

fn dpi_at_monitor(bounds: RectPx) -> Result<u32> {
    // GetDpiForWindow returns the effective DPI of the monitor containing the
    // window. A hidden one-pixel PMv2 window avoids GetDpiForMonitor's
    // process-awareness-dependent behavior.
    let x = (i64::from(bounds.x) + i64::from(bounds.width / 2)) as i32;
    let y = (i64::from(bounds.y) + i64::from(bounds.height / 2)) as i32;
    // SAFETY: STATIC is a system window class. The window is never shown.
    let hwnd: HWND = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            x,
            y,
            1,
            1,
            None,
            None,
            None,
            None,
        )
    }
    .map_err(|e| AppError::win32("create DPI probe window", e))?;
    // SAFETY: The probe is live on this thread and is destroyed immediately.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    unsafe { DestroyWindow(hwnd) }.map_err(|e| AppError::win32("destroy DPI probe window", e))?;
    if dpi == 0 {
        return Err(AppError::message("GetDpiForWindow", "DPI unavailable"));
    }
    Ok(dpi)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn monitor(x: i32, y: i32, w: u32, h: u32, dpi: u32) -> MonitorRect {
        MonitorRect {
            bounds_px: RectPx::new(x, y, w, h),
            dpi,
        }
    }
    #[test]
    fn layout_handles_negative_origins_gaps_and_order() {
        let left = monitor(-2560, -360, 2560, 1440, 144);
        let right = monitor(0, 0, 3840, 2160, 192);
        let a = DisplayLayout::from_monitors(vec![right, left]).unwrap();
        let b = DisplayLayout::from_monitors(vec![left, right]).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.bounds, RectPx::new(-2560, -360, 6400, 2520));
        assert_ne!(
            a,
            DisplayLayout::from_monitors(vec![monitor(-2560, -360, 2560, 1440, 120), right])
                .unwrap()
        );
    }
    #[test]
    fn rejects_invalid_layouts() {
        assert!(DisplayLayout::from_monitors(vec![]).is_err());
        assert!(DisplayLayout::from_monitors(vec![monitor(0, 0, 1, 1, 0)]).is_err());
        assert!(
            DisplayLayout::from_monitors(vec![
                monitor(i32::MIN, 0, 1, 1, 96),
                monitor(0, 0, 1, 1, 96)
            ])
            .is_err()
        );
    }

    #[test]
    fn detects_topology_and_dpi_changes_even_with_identical_bounds() {
        let left = monitor(-1920, 0, 1920, 1080, 96);
        let right = monitor(0, 0, 2560, 1440, 144);
        let original = DisplayLayout::from_monitors(vec![left, right]).unwrap();
        let dpi_changed =
            DisplayLayout::from_monitors(vec![left, MonitorRect { dpi: 192, ..right }]).unwrap();
        let removed =
            DisplayLayout::from_monitors(vec![monitor(-1920, 0, 4480, 1440, 96)]).unwrap();
        assert_eq!(original.bounds, dpi_changed.bounds);
        assert_eq!(original.bounds, removed.bounds);
        assert!(original.validate_unchanged(&original).is_ok());
        assert!(original.validate_unchanged(&dpi_changed).is_err());
        assert!(original.validate_unchanged(&removed).is_err());
    }

    #[test]
    fn live_layout_matches_virtual_screen() {
        let _dpi = DpiContext::per_monitor_v2().unwrap();
        let layout = current_layout().expect("enumerate physical monitors");
        assert_eq!(
            layout.bounds,
            crate::capture::gdi::virtual_desktop_rect().unwrap()
        );
        assert!(layout.monitors.iter().all(|m| m.dpi > 0));
        println!("Physical layout: {layout:?}");
    }
}
