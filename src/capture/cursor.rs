//! Separate cursor capture and GDI compositing with hotspot and virtual-desktop handling.

use windows::Win32::Graphics::Gdi::{DeleteObject, HDC, HGDIOBJ};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, HCURSOR, HICON,
    ICONINFO,
};

use crate::error::{AppError, Result};
use crate::image::RectPx;

/// Captured metadata for the active system cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorMeta {
    pub screen_x: i32,
    pub screen_y: i32,
    pub hotspot_x: i32,
    pub hotspot_y: i32,
}

/// RAII guard for the GDI bitmaps returned by `GetIconInfo`.
struct IconInfoGuard(ICONINFO);

impl Drop for IconInfoGuard {
    fn drop(&mut self) {
        // SAFETY: `GetIconInfo` creates new bitmaps owned by the caller that must be freed via
        // `DeleteObject`.
        unsafe {
            if !self.0.hbmMask.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.0.hbmMask.0));
            }
            if !self.0.hbmColor.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.0.hbmColor.0));
            }
        }
    }
}

/// Computes the top-left pixel position where a cursor icon should be drawn inside `region`.
pub fn cursor_draw_origin(
    screen_x: i32,
    screen_y: i32,
    hotspot_x: i32,
    hotspot_y: i32,
    region: RectPx,
) -> (i32, i32) {
    (
        screen_x - hotspot_x - region.x,
        screen_y - hotspot_y - region.y,
    )
}

/// Queries the currently visible system cursor and its hotspot.
///
/// Returns `Ok(None)` when the cursor is hidden or absent.
pub fn query_visible_cursor() -> Result<Option<(HCURSOR, CursorMeta)>> {
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };

    // SAFETY: `info.cbSize` is initialized and `info` is writable.
    unsafe { GetCursorInfo(&mut info) }.map_err(|e| AppError::win32("GetCursorInfo", e))?;

    if (info.flags.0 & CURSOR_SHOWING.0) == 0 || info.hCursor.is_invalid() {
        return Ok(None);
    }

    let mut icon_info = ICONINFO::default();
    // SAFETY: `info.hCursor` is a valid shared system cursor handle; `IconInfoGuard` frees
    // the created mask/color bitmaps on drop.
    unsafe { GetIconInfo(HICON(info.hCursor.0), &mut icon_info) }
        .map_err(|e| AppError::win32("GetIconInfo", e))?;
    let icon_guard = IconInfoGuard(icon_info);

    let meta = CursorMeta {
        screen_x: info.ptScreenPos.x,
        screen_y: info.ptScreenPos.y,
        hotspot_x: icon_guard.0.xHotspot as i32,
        hotspot_y: icon_guard.0.yHotspot as i32,
    };

    Ok(Some((info.hCursor, meta)))
}

/// Captures the active system cursor and composites it onto `target_dc` using region-local
/// physical pixel coordinates.
///
/// Returns `Ok(true)` if a visible cursor was drawn, or `Ok(false)` if hidden/absent.
pub fn composite_cursor(target_dc: HDC, region: RectPx) -> Result<bool> {
    let Some((cursor, meta)) = query_visible_cursor()? else {
        return Ok(false);
    };
    composite_cursor_snapshot(target_dc, region, cursor, meta)?;
    Ok(true)
}

pub(super) fn composite_cursor_snapshot(
    target_dc: HDC,
    region: RectPx,
    cursor: HCURSOR,
    meta: CursorMeta,
) -> Result<()> {
    let (draw_x, draw_y) = cursor_draw_origin(
        meta.screen_x,
        meta.screen_y,
        meta.hotspot_x,
        meta.hotspot_y,
        region,
    );

    // SAFETY: `target_dc` is a valid memory DC backed by the capture DIB, and `cursor` is the
    // active system cursor returned by `GetCursorInfo`. `DrawIconEx` clips to the DC bounds.
    unsafe {
        DrawIconEx(
            target_dc,
            draw_x,
            draw_y,
            HICON(cursor.0),
            0,
            0,
            0,
            None,
            DI_NORMAL,
        )
    }
    .map_err(|e| AppError::win32("DrawIconEx", e))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_cursor_draw_origin_with_hotspot_and_negative_virtual_origin() {
        let region = RectPx::new(-1920, -1080, 4480, 2520);
        // Cursor at (-100, 200) with hotspot (12, 8) inside virtual desktop starting at (-1920, -1080).
        let (x, y) = cursor_draw_origin(-100, 200, 12, 8, region);
        assert_eq!(x, 1808);
        assert_eq!(y, 1272);
    }

    #[test]
    fn computes_cursor_draw_origin_at_primary_monitor_origin() {
        let region = RectPx::new(0, 0, 2560, 1440);
        assert_eq!(cursor_draw_origin(50, 80, 4, 4, region), (46, 76));
    }
}
