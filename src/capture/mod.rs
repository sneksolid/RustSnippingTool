//! Hybrid screenshot capture backend (UI-independent).
//!
//! Blocking capture work runs on worker threads (`std::thread` + `mpsc`), never on the UI thread.

pub mod cursor;
pub mod gdi;
pub mod print_window;
pub mod wgc;
pub mod windows_enum;

use std::sync::mpsc::{self, Receiver};
use std::thread;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::HMONITOR;

use crate::error::{AppError, Result};
use crate::image::Bitmap;
use crate::log_warn;
use crate::platform::display::{self, DisplayLayout};

/// Capture backend that produced a screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureBackend {
    Gdi,
    WgcMonitor,
    WgcWindow,
    PrintWindowFallback,
}

/// Options controlling screenshot capture behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureOptions {
    pub include_cursor: bool,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            include_cursor: true,
        }
    }
}

/// Result of a completed screenshot capture operation.
#[derive(Debug)]
pub struct CaptureOutput {
    pub bitmap: Bitmap,
    pub origin_x: i32,
    pub origin_y: i32,
    pub backend: CaptureBackend,
    pub cursor_composited: bool,
}

/// Captures the desktop with GDI primary and WGC primary-monitor fallback on GDI failure.
pub fn capture_desktop_with_fallback(options: CaptureOptions) -> Result<CaptureOutput> {
    capture_desktop_with_layout(options).map(|(output, _)| output)
}

/// Reject frames collected across a display or DPI reconfiguration.
pub fn capture_desktop_with_layout(
    options: CaptureOptions,
) -> Result<(CaptureOutput, DisplayLayout)> {
    let _dpi = display::DpiContext::per_monitor_v2()?;
    let before = display::current_layout()?;
    let output = capture_desktop_frame(options, before.bounds)?;
    let after = display::current_layout()?;
    before.validate_unchanged(&after)?;
    if output.origin_x != before.bounds.x
        || output.origin_y != before.bounds.y
        || output.bitmap.width() != before.bounds.width
        || output.bitmap.height() != before.bounds.height
    {
        return Err(AppError::message(
            "desktop capture",
            "display layout changed or capture did not cover the desktop; retry",
        ));
    }
    Ok((output, before))
}

fn capture_desktop_frame(
    options: CaptureOptions,
    desktop: crate::image::RectPx,
) -> Result<CaptureOutput> {
    match gdi::capture_virtual_desktop(options) {
        Ok(output) => Ok(output),
        Err(gdi_err) => {
            log_warn!(
                "GDI desktop capture failed ({gdi_err}); falling back to WGC monitor capture"
            );
            let output =
                wgc::capture_monitor(wgc::primary_monitor(), options).map_err(|wgc_err| {
                    AppError::message("desktop capture", format!("GDI: {gdi_err}; WGC: {wgc_err}"))
                })?;
            if output.origin_x != desktop.x
                || output.origin_y != desktop.y
                || output.bitmap.width() != desktop.width
                || output.bitmap.height() != desktop.height
            {
                return Err(AppError::message(
                    "desktop capture",
                    format!("GDI: {gdi_err}; WGC fallback covers only the primary monitor"),
                ));
            }
            Ok(output)
        }
    }
}

/// Captures a single top-level window using WGC primary, falling back to best-effort
/// `PrintWindow(PW_RENDERFULLCONTENT)` only when WGC fails or is unavailable.
pub fn capture_window_with_fallback(hwnd: HWND, options: CaptureOptions) -> Result<CaptureOutput> {
    let _dpi = display::DpiContext::per_monitor_v2()?;
    match wgc::capture_window(hwnd, options) {
        Ok(output) => Ok(output),
        Err(wgc_err) => {
            log_warn!(
                "WGC window capture failed ({wgc_err}); attempting best-effort PrintWindow fallback"
            );
            print_window::capture_window_best_effort(hwnd, options).map_err(|print_err| {
                AppError::message(
                    "window capture",
                    format!("WGC: {wgc_err}; PrintWindow: {print_err}"),
                )
            })
        }
    }
}

/// Runs a GDI virtual-desktop capture (with WGC fallback) off the calling thread via `mpsc`.
pub fn spawn_desktop_capture(options: CaptureOptions) -> Receiver<Result<CaptureOutput>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let result = capture_desktop_with_fallback(options);
        let _ = tx.send(result);
    });
    rx
}

/// Runs a window capture (WGC primary, best-effort `PrintWindow` fallback) off the calling thread.
pub fn spawn_window_capture(
    hwnd: HWND,
    options: CaptureOptions,
) -> Receiver<Result<CaptureOutput>> {
    let hwnd_raw = hwnd.0 as usize;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let target = HWND(hwnd_raw as *mut core::ffi::c_void);
        let result = capture_window_with_fallback(target, options);
        let _ = tx.send(result);
    });
    rx
}

/// Runs a WGC monitor capture off the calling thread and delivers the result via `mpsc`.
pub fn spawn_monitor_capture(
    monitor: HMONITOR,
    options: CaptureOptions,
) -> Receiver<Result<CaptureOutput>> {
    let mon_raw = monitor.0 as usize;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let target = HMONITOR(mon_raw as *mut core::ffi::c_void);
        let result = wgc::capture_monitor(target, options);
        let _ = tx.send(result);
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawns_off_thread_desktop_capture() {
        let rx = spawn_desktop_capture(CaptureOptions {
            include_cursor: true,
        });
        let output = rx
            .recv()
            .expect("worker thread sent result")
            .expect("capture succeeded");
        assert_eq!(output.backend, CaptureBackend::Gdi);
        assert!(output.bitmap.width() > 0 && output.bitmap.height() > 0);
        assert!(output.bitmap.is_fully_opaque());
    }

    #[test]
    fn captures_real_window_via_wgc_and_print_window_fallback() {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };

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

        let windows = windows_enum::enumerate_capturable_windows(&[]).expect("enumerate windows");
        let target = windows
            .into_iter()
            .find(|w| !w.title.is_empty() && w.bounds_px.width >= 200 && w.bounds_px.height >= 200)
            .expect("at least one real capturable top-level window on desktop");

        // Verify hit-testing finds a window at the target center.
        let cx = target.bounds_px.x + (target.bounds_px.width / 2) as i32;
        let cy = target.bounds_px.y + (target.bounds_px.height / 2) as i32;
        let hit = windows_enum::hit_test_window_at(cx, cy, &[]).expect("hit test");
        assert!(
            hit.is_some(),
            "expected a capturable window at ({cx}, {cy})"
        );

        // 1. Primary WGC window capture (off UI thread via coordinator).
        let wgc_out = spawn_window_capture(
            target.hwnd,
            CaptureOptions {
                include_cursor: false,
            },
        )
        .recv()
        .expect("worker replied")
        .expect("window capture succeeded");
        wgc_out.bitmap.validate().expect("valid WGC window bitmap");
        assert_eq!(wgc_out.backend, CaptureBackend::WgcWindow);
        println!(
            "WGC window capture: title='{}' bounds={}x{} captured={}x{} stride={} opaque={}",
            target.title,
            target.bounds_px.width,
            target.bounds_px.height,
            wgc_out.bitmap.width(),
            wgc_out.bitmap.height(),
            wgc_out.bitmap.stride(),
            wgc_out.bitmap.is_fully_opaque()
        );

        // 2. Best-effort PrintWindow(PW_RENDERFULLCONTENT) fallback directly verified.
        let pw_res = print_window::capture_window_best_effort(
            target.hwnd,
            CaptureOptions {
                include_cursor: false,
            },
        );
        match &pw_res {
            Ok(pw_out) => {
                pw_out.bitmap.validate().expect("valid PrintWindow bitmap");
                assert_eq!(pw_out.backend, CaptureBackend::PrintWindowFallback);
                println!(
                    "PrintWindow fallback: title='{}' captured={}x{} stride={} opaque={}",
                    target.title,
                    pw_out.bitmap.width(),
                    pw_out.bitmap.height(),
                    pw_out.bitmap.stride(),
                    pw_out.bitmap.is_fully_opaque()
                );
            }
            Err(err) => {
                // Strictly best-effort: report actual OS/target result honestly.
                println!(
                    "PrintWindow fallback unavailable for '{}': {err}",
                    target.title
                );
            }
        }

        if let Ok(dump_dir) = std::env::var("SNIPPING_TOOL_DUMP_DIR")
            && !dump_dir.is_empty()
        {
            write_bmp(&format!("{dump_dir}\\wgc_window_3b.bmp"), &wgc_out.bitmap)
                .expect("write WGC window BMP");
            if let Ok(pw_out) = pw_res {
                write_bmp(&format!("{dump_dir}\\pw_window_3b.bmp"), &pw_out.bitmap)
                    .expect("write PrintWindow BMP");
            }
        }
    }

    fn write_bmp(path: &str, bitmap: &Bitmap) -> std::io::Result<()> {
        use std::io::Write;
        let pixel_bytes = bitmap.pixels().len() as u32;
        let file_size = 14u32 + 40u32 + pixel_bytes;
        let mut f = std::fs::File::create(path)?;
        f.write_all(b"BM")?;
        f.write_all(&file_size.to_le_bytes())?;
        f.write_all(&0u16.to_le_bytes())?;
        f.write_all(&0u16.to_le_bytes())?;
        f.write_all(&54u32.to_le_bytes())?;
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
}
