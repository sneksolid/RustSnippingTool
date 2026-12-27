//! Frozen-frame multi-monitor selection overlay (Rectangular, Freeform, Window, Fullscreen).

use std::cell::RefCell;
use std::ptr;
use std::rc::Rc;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_1, VK_2, VK_3, VK_4, VK_ESCAPE, VK_F,
    VK_R, VK_RETURN, VK_S, VK_W,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
    GetCursorPos, GetMessageW, GetWindowLongPtrW, IDC_CROSS, LoadCursorW, MSG, PostQuitMessage,
    RegisterClassExW, SW_SHOW, SetForegroundWindow, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_PAINT,
    WM_RBUTTONUP, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::PCWSTR;

use crate::capture::windows_enum::{WindowTarget, enumerate_capturable_windows};
use crate::capture::{
    CaptureBackend, CaptureOptions, CaptureOutput, capture_desktop_with_layout,
    capture_window_with_fallback,
};
use crate::error::{AppError, Result};
use crate::gfx::d2d::OverlayDrawParams;
use crate::gfx::{GpuBitmap, GraphicsStack};
use crate::image::{Bitmap, PointPx, RectPx};
use crate::platform::display;
pub use crate::platform::display::MonitorRect;
use crate::platform::dpi::{SizePx, dip_to_px};
use crate::{log_info, log_warn};

/// Active selection mode in the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMode {
    Rectangular,
    Freeform,
    Window,
    Fullscreen,
}

impl SelectionMode {
    pub fn hint(self) -> &'static str {
        match self {
            Self::Rectangular => "Drag to select area  |  Release to capture  |  Esc cancel",
            Self::Freeform => "Drag freeform shape  |  1-4 switch mode  |  Esc cancel",
            Self::Window => "Click a window to capture  |  1-4 switch mode  |  Esc cancel",
            Self::Fullscreen => "Click a monitor to capture  |  1-4 switch mode  |  Esc cancel",
        }
    }
}

/// Interactive button in the floating overlay toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarButton {
    Rectangular,
    Freeform,
    Window,
    Fullscreen,
    Cancel,
}

impl ToolbarButton {
    pub const ALL: [Self; 5] = [
        Self::Rectangular,
        Self::Freeform,
        Self::Window,
        Self::Fullscreen,
        Self::Cancel,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rectangular => "Rect",
            Self::Freeform => "Free",
            Self::Window => "Window",
            Self::Fullscreen => "Full",
            Self::Cancel => "Close",
        }
    }

    pub fn mode(self) -> Option<SelectionMode> {
        match self {
            Self::Rectangular => Some(SelectionMode::Rectangular),
            Self::Freeform => Some(SelectionMode::Freeform),
            Self::Window => Some(SelectionMode::Window),
            Self::Fullscreen => Some(SelectionMode::Fullscreen),
            Self::Cancel => None,
        }
    }
}

/// Computed layout for the floating DPI-scaled mode toolbar (in overlay-local physical pixels).
#[derive(Debug, Clone)]
pub struct ToolbarLayout {
    pub bar_rect: RectPx,
    pub button_rects: [(ToolbarButton, RectPx); 5],
}

impl ToolbarLayout {
    /// Centers the toolbar horizontally near the top of `monitor_rect` in overlay-local pixels.
    pub fn compute(desktop_origin: PointPx, monitor: MonitorRect) -> Self {
        let dpi = monitor.dpi.max(96);
        let btn_w = dip_to_px(58, dpi);
        let btn_h = dip_to_px(36, dpi);
        let gap = dip_to_px(4, dpi);
        let pad_x = dip_to_px(6, dpi);
        let pad_y = dip_to_px(6, dpi);
        let top_margin = dip_to_px(18, dpi);

        let total_w = pad_x * 2 + btn_w * 5 + gap * 4;
        let total_h = pad_y * 2 + btn_h;
        let mon_local_x = monitor.bounds_px.x - desktop_origin.x;
        let mon_local_y = monitor.bounds_px.y - desktop_origin.y;
        let bar_x = mon_local_x + ((monitor.bounds_px.width as i32 - total_w) / 2).max(0);
        let bar_y = mon_local_y + top_margin;

        let mut buttons = [(ToolbarButton::Rectangular, RectPx::new(0, 0, 0, 0)); 5];
        for (i, &btn) in ToolbarButton::ALL.iter().enumerate() {
            let bx = bar_x + pad_x + (i as i32) * (btn_w + gap);
            let by = bar_y + pad_y;
            buttons[i] = (btn, RectPx::new(bx, by, btn_w as u32, btn_h as u32));
        }

        Self {
            bar_rect: RectPx::new(bar_x, bar_y, total_w as u32, total_h as u32),
            button_rects: buttons,
        }
    }

    pub fn hit_test_button(&self, local_x: i32, local_y: i32) -> Option<ToolbarButton> {
        for &(btn, r) in &self.button_rects {
            if point_in_rect(local_x, local_y, r) {
                return Some(btn);
            }
        }
        None
    }

    pub fn contains(&self, local_x: i32, local_y: i32) -> bool {
        point_in_rect(local_x, local_y, self.bar_rect)
    }
}

/// Outcome returned when the user completes or cancels selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayOutcome {
    CropRect(RectPx),
    CropPolygon(Vec<PointPx>),
    CaptureWindow(WindowTarget),
    Cancelled,
}

/// Result of a complete overlay capture workflow.
#[derive(Debug)]
pub struct OverlaySessionResult {
    pub output: CaptureOutput,
    pub mode: SelectionMode,
}

/// Pure, unit-testable state machine for the multi-monitor selection overlay.
#[derive(Debug, Clone)]
pub struct OverlayState {
    pub desktop_rect: RectPx,
    pub monitors: Vec<MonitorRect>,
    pub active_monitor: MonitorRect,
    pub toolbar: ToolbarLayout,
    pub mode: SelectionMode,
    pub windows: Vec<WindowTarget>,
    pub cursor_local: PointPx,
    pub dragging: bool,
    pub drag_start: PointPx,
    pub drag_current: PointPx,
    pub selection_rect: Option<RectPx>,
    pub freeform_points: Vec<PointPx>,
    pub hovered_window: Option<usize>,
    pub hovered_button: Option<ToolbarButton>,
    pub outcome: Option<OverlayOutcome>,
}

impl OverlayState {
    pub fn new(
        desktop_rect: RectPx,
        monitors: Vec<MonitorRect>,
        active_monitor: MonitorRect,
        windows: Vec<WindowTarget>,
        initial_mode: SelectionMode,
        cursor_local: PointPx,
    ) -> Self {
        let origin = PointPx::new(desktop_rect.x, desktop_rect.y);
        let toolbar = ToolbarLayout::compute(origin, active_monitor);
        let mut state = Self {
            desktop_rect,
            monitors,
            active_monitor,
            toolbar,
            mode: initial_mode,
            windows,
            cursor_local,
            dragging: false,
            drag_start: cursor_local,
            drag_current: cursor_local,
            selection_rect: None,
            freeform_points: Vec::new(),
            hovered_window: None,
            hovered_button: None,
            outcome: None,
        };
        state.update_hover(cursor_local);
        state
    }

    pub fn set_mode(&mut self, mode: SelectionMode) {
        self.mode = mode;
        self.dragging = false;
        self.selection_rect = None;
        self.freeform_points.clear();
        self.update_hover(self.cursor_local);
    }

    pub fn active_rect_local(&self) -> Option<RectPx> {
        match self.mode {
            SelectionMode::Rectangular => {
                if self.dragging {
                    normalize_rect(self.drag_start, self.drag_current, self.desktop_rect)
                } else {
                    self.selection_rect
                }
            }
            SelectionMode::Window => self
                .hovered_window
                .and_then(|idx| self.windows.get(idx))
                .and_then(|w| self.screen_rect_to_local_clamped(w.bounds_px)),
            SelectionMode::Fullscreen => {
                self.screen_rect_to_local_clamped(self.active_monitor.bounds_px)
            }
            _ => None,
        }
    }

    pub fn screen_rect_to_local_clamped(&self, rect: RectPx) -> Option<RectPx> {
        let left = (i64::from(rect.x) - i64::from(self.desktop_rect.x)).max(0);
        let top = (i64::from(rect.y) - i64::from(self.desktop_rect.y)).max(0);
        let right = (rect.right() - self.desktop_rect.x as i64).min(self.desktop_rect.width as i64);
        let bottom =
            (rect.bottom() - self.desktop_rect.y as i64).min(self.desktop_rect.height as i64);
        if right <= left || bottom <= top {
            return None;
        }
        Some(RectPx::new(
            left as i32,
            top as i32,
            (right - left) as u32,
            (bottom - top) as u32,
        ))
    }

    pub fn update_hover(&mut self, local_pt: PointPx) {
        self.cursor_local = local_pt;

        // Update active monitor when hovering across monitors (when not dragging).
        if !self.dragging {
            let sx = self.desktop_rect.x.saturating_add(local_pt.x);
            let sy = self.desktop_rect.y.saturating_add(local_pt.y);
            if let Some(&mon) = self
                .monitors
                .iter()
                .find(|m| point_in_rect(sx, sy, m.bounds_px))
                && mon != self.active_monitor
            {
                self.active_monitor = mon;
                self.toolbar = ToolbarLayout::compute(
                    PointPx::new(self.desktop_rect.x, self.desktop_rect.y),
                    mon,
                );
            }
        }

        self.hovered_button = self.toolbar.hit_test_button(local_pt.x, local_pt.y);

        if self.mode == SelectionMode::Window && self.hovered_button.is_none() {
            let sx = self.desktop_rect.x.saturating_add(local_pt.x);
            let sy = self.desktop_rect.y.saturating_add(local_pt.y);
            self.hovered_window = self
                .windows
                .iter()
                .position(|w| point_in_rect(sx, sy, w.bounds_px));
        } else {
            self.hovered_window = None;
        }
    }

    /// Handles pointer motion; returns `true` if a repaint is required.
    pub fn on_mouse_move(&mut self, local_pt: PointPx) -> bool {
        let prev_btn = self.hovered_button;
        let prev_win = self.hovered_window;
        let prev_mon = self.active_monitor;
        self.update_hover(local_pt);

        if self.dragging {
            self.drag_current = self.clamp_local(local_pt);
            let point = self.drag_current;
            if self.mode == SelectionMode::Freeform
                && should_append_freeform_point(&self.freeform_points, point)
            {
                self.freeform_points.push(point);
            }
            return true;
        }

        prev_btn != self.hovered_button
            || prev_win != self.hovered_window
            || prev_mon != self.active_monitor
    }

    /// Handles left mouse button down; returns `true` if mouse capture should be started.
    pub fn on_left_down(&mut self, local_pt: PointPx) -> bool {
        self.update_hover(local_pt);
        if let Some(btn) = self.toolbar.hit_test_button(local_pt.x, local_pt.y) {
            match btn.mode() {
                Some(new_mode) => self.set_mode(new_mode),
                None => self.outcome = Some(OverlayOutcome::Cancelled),
            }
            return false;
        }
        if self.toolbar.contains(local_pt.x, local_pt.y) {
            return false;
        }

        match self.mode {
            SelectionMode::Rectangular => {
                let local_pt = self.clamp_local(local_pt);
                let resize_anchor = self.selection_rect.and_then(|rect| {
                    let radius = dip_to_px(10, self.active_monitor.dpi);
                    let right = rect.x + rect.width as i32;
                    let bottom = rect.y + rect.height as i32;
                    [
                        (PointPx::new(rect.x, rect.y), PointPx::new(right, bottom)),
                        (PointPx::new(right, rect.y), PointPx::new(rect.x, bottom)),
                        (PointPx::new(rect.x, bottom), PointPx::new(right, rect.y)),
                        (PointPx::new(right, bottom), PointPx::new(rect.x, rect.y)),
                    ]
                    .into_iter()
                    .find_map(|(corner, opposite)| {
                        ((local_pt.x - corner.x).abs() <= radius
                            && (local_pt.y - corner.y).abs() <= radius)
                            .then_some(opposite)
                    })
                });
                self.dragging = true;
                self.drag_start = resize_anchor.unwrap_or(local_pt);
                self.drag_current = local_pt;
                self.selection_rect = None;
                true
            }
            SelectionMode::Freeform => {
                self.dragging = true;
                self.drag_start = local_pt;
                self.drag_current = local_pt;
                self.freeform_points.clear();
                self.freeform_points.push(local_pt);
                true
            }
            SelectionMode::Window => {
                if let Some(idx) = self.hovered_window
                    && let Some(target) = self.windows.get(idx).cloned()
                {
                    self.outcome = Some(OverlayOutcome::CaptureWindow(target));
                }
                false
            }
            SelectionMode::Fullscreen => {
                if let Some(rect) = self.screen_rect_to_local_clamped(self.active_monitor.bounds_px)
                {
                    self.outcome = Some(OverlayOutcome::CropRect(rect));
                }
                false
            }
        }
    }

    /// Handles left mouse button up.
    pub fn on_left_up(&mut self, local_pt: PointPx) {
        if !self.dragging {
            return;
        }
        self.dragging = false;
        self.drag_current = self.clamp_local(local_pt);

        match self.mode {
            SelectionMode::Rectangular => {
                if let Some(rect) =
                    normalize_rect(self.drag_start, self.drag_current, self.desktop_rect)
                    && rect.width >= 2
                    && rect.height >= 2
                {
                    self.selection_rect = Some(rect);
                    self.outcome = Some(OverlayOutcome::CropRect(rect));
                }
            }
            SelectionMode::Freeform => {
                let point = self.drag_current;
                if should_append_freeform_point(&self.freeform_points, point) {
                    self.freeform_points.push(point);
                }
                if self.freeform_points.len() >= 3 {
                    let pts = std::mem::take(&mut self.freeform_points);
                    if let Some(bounds) = polygon_bounds(&pts)
                        && bounds.width >= 2
                        && bounds.height >= 2
                    {
                        self.outcome = Some(OverlayOutcome::CropPolygon(pts));
                    }
                } else {
                    self.freeform_points.clear();
                }
            }
            SelectionMode::Window | SelectionMode::Fullscreen => {}
        }
    }

    pub fn on_cancel(&mut self) {
        self.dragging = false;
        self.freeform_points.clear();
        self.outcome = Some(OverlayOutcome::Cancelled);
    }

    fn clamp_local(&self, point: PointPx) -> PointPx {
        PointPx::new(
            point.x.clamp(0, self.desktop_rect.width as i32),
            point.y.clamp(0, self.desktop_rect.height as i32),
        )
    }

    pub fn on_confirm_key(&mut self) {
        let rect = match self.mode {
            SelectionMode::Rectangular if !self.dragging => self.selection_rect,
            SelectionMode::Fullscreen => {
                self.screen_rect_to_local_clamped(self.active_monitor.bounds_px)
            }
            SelectionMode::Window => {
                if let Some(target) = self
                    .hovered_window
                    .and_then(|idx| self.windows.get(idx))
                    .cloned()
                {
                    self.outcome = Some(OverlayOutcome::CaptureWindow(target));
                }
                None
            }
            _ => None,
        };
        if let Some(rect) = rect {
            self.outcome = Some(OverlayOutcome::CropRect(rect));
        }
    }
}

struct FrozenDesktop {
    bitmap: Rc<Bitmap>,
    origin_x: i32,
    origin_y: i32,
    backend: crate::capture::CaptureBackend,
    cursor_composited: bool,
}

impl From<CaptureOutput> for FrozenDesktop {
    fn from(output: CaptureOutput) -> Self {
        Self {
            bitmap: Rc::new(output.bitmap),
            origin_x: output.origin_x,
            origin_y: output.origin_y,
            backend: output.backend,
            cursor_composited: output.cursor_composited,
        }
    }
}

/// Applies the selection to the frozen desktop or window capture backend.
fn resolve_outcome(
    outcome: OverlayOutcome,
    snapshot: FrozenDesktop,
    mode: SelectionMode,
    options: CaptureOptions,
) -> Result<Option<OverlaySessionResult>> {
    match outcome {
        OverlayOutcome::Cancelled => Ok(None),
        OverlayOutcome::CropRect(local_rect) => {
            let full =
                local_rect == RectPx::new(0, 0, snapshot.bitmap.width(), snapshot.bitmap.height());
            let cropped = if full {
                match Rc::try_unwrap(snapshot.bitmap) {
                    Ok(bitmap) => bitmap,
                    Err(shared) => shared.crop(local_rect)?,
                }
            } else {
                snapshot.bitmap.crop(local_rect)?
            };
            Ok(Some(OverlaySessionResult {
                output: CaptureOutput {
                    bitmap: cropped,
                    origin_x: snapshot.origin_x + local_rect.x,
                    origin_y: snapshot.origin_y + local_rect.y,
                    backend: snapshot.backend,
                    cursor_composited: snapshot.cursor_composited,
                },
                mode,
            }))
        }
        OverlayOutcome::CropPolygon(points) => {
            let (masked, bounds) = snapshot.bitmap.crop_polygon_mask(&points)?;
            Ok(Some(OverlaySessionResult {
                output: CaptureOutput {
                    bitmap: masked,
                    origin_x: snapshot.origin_x + bounds.x,
                    origin_y: snapshot.origin_y + bounds.y,
                    backend: snapshot.backend,
                    cursor_composited: snapshot.cursor_composited,
                },
                mode,
            }))
        }
        OverlayOutcome::CaptureWindow(target) => {
            let captured = capture_window_with_fallback(target.hwnd, options)?;
            Ok(Some(OverlaySessionResult {
                output: captured,
                mode,
            }))
        }
    }
}

/// Runs a full frozen-frame multi-monitor selection overlay session.
///
/// Caller should hide the app's own visible windows before invoking this function.
pub fn run_selection_overlay(
    initial_mode: SelectionMode,
    options: CaptureOptions,
    exclude_hwnds: &[HWND],
) -> Result<Option<OverlaySessionResult>> {
    let _dpi = display::DpiContext::per_monitor_v2()?;
    // Wait for compositor flush so any recently hidden app window is absent from the snapshot.
    // SAFETY: `DwmFlush` has no preconditions on Windows Vista+.
    let _ = unsafe { DwmFlush() };

    let (output, layout) = capture_desktop_with_layout(options)?;
    let snapshot = FrozenDesktop::from(output);
    let desktop_rect = RectPx::new(
        snapshot.origin_x,
        snapshot.origin_y,
        snapshot.bitmap.width(),
        snapshot.bitmap.height(),
    );
    let monitors = layout.monitors.clone();
    let cursor_screen = current_cursor_pos().unwrap_or(POINT {
        x: desktop_rect.x + desktop_rect.width as i32 / 2,
        y: desktop_rect.y + desktop_rect.height as i32 / 2,
    });
    let active_monitor =
        monitor_at_point(&monitors, cursor_screen.x, cursor_screen.y).unwrap_or(monitors[0]);
    let windows = match enumerate_capturable_windows(exclude_hwnds) {
        Ok(windows) => windows,
        Err(err) => {
            log_warn!("window enumeration failed: {err}");
            Vec::new()
        }
    };
    let cursor_local = PointPx::new(
        cursor_screen.x - desktop_rect.x,
        cursor_screen.y - desktop_rect.y,
    );

    let state = Rc::new(RefCell::new(OverlayState::new(
        desktop_rect,
        monitors,
        active_monitor,
        windows,
        initial_mode,
        cursor_local,
    )));

    let outcome = run_overlay_window(Rc::clone(&snapshot.bitmap), &state)?;
    layout.validate_unchanged(&display::current_layout()?)?;
    let final_mode = state.borrow().mode;
    let resolved = resolve_outcome(outcome, snapshot, final_mode, options)?;
    if let Some(res) = &resolved {
        log_info!(
            "selection completed: mode={:?} backend={:?} {}x{} px origin=({}, {})",
            res.mode,
            res.output.backend,
            res.output.bitmap.width(),
            res.output.bitmap.height(),
            res.output.origin_x,
            res.output.origin_y
        );
    } else {
        log_info!("selection cancelled");
    }
    Ok(resolved)
}

struct OverlayWindowCtx {
    state: Rc<RefCell<OverlayState>>,
    stack: GraphicsStack,
    source: Rc<Bitmap>,
    snapshot_gpu: Option<GpuBitmap>,
    failure: Option<AppError>,
}

fn run_overlay_window(
    snapshot: Rc<Bitmap>,
    state: &Rc<RefCell<OverlayState>>,
) -> Result<OverlayOutcome> {
    let class_wide: Vec<u16> = "SnippingTool.SelectionOverlay\0".encode_utf16().collect();
    let title_wide: Vec<u16> = "Snipping Tool Selection\0".encode_utf16().collect();

    // SAFETY: `None` retrieves the current module instance.
    let module =
        unsafe { GetModuleHandleW(None) }.map_err(|e| AppError::win32("GetModuleHandleW", e))?;
    let hinstance: HINSTANCE = module.into();

    // SAFETY: `IDC_CROSS` is a valid predefined system cursor.
    let cursor = unsafe { LoadCursorW(None, IDC_CROSS) }
        .map_err(|e| AppError::win32("LoadCursorW(IDC_CROSS)", e))?;

    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(overlay_wnd_proc),
        hInstance: hinstance,
        hCursor: cursor,
        lpszClassName: PCWSTR::from_raw(class_wide.as_ptr()),
        ..Default::default()
    };

    // SAFETY: `wc` is valid for `RegisterClassExW`. Ignore ERROR_CLASS_ALREADY_EXISTS.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        let err = AppError::last_win32("RegisterClassExW(overlay)");
        let already = windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS.to_hresult();
        if err.hresult() != Some(already) {
            return Err(err);
        }
    }

    let desktop = state.borrow().desktop_rect;
    let active_dpi = state.borrow().active_monitor.dpi;

    // SAFETY: Creates one topmost borderless overlay across the entire virtual desktop.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            PCWSTR::from_raw(class_wide.as_ptr()),
            PCWSTR::from_raw(title_wide.as_ptr()),
            WS_POPUP,
            desktop.x,
            desktop.y,
            desktop.width as i32,
            desktop.height as i32,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|e| AppError::win32("CreateWindowExW(overlay)", e))?;

    let size_px = SizePx::new(desktop.width, desktop.height);
    let graphics = (|| {
        let stack = GraphicsStack::create_for_desktop(hwnd, size_px, active_dpi)?;
        let snapshot_gpu = stack.create_desktop_bitmap(&snapshot)?;
        Ok((stack, snapshot_gpu))
    })();
    let (stack, snapshot_gpu) = match graphics {
        Ok(graphics) => graphics,
        Err(err) => {
            // SAFETY: The overlay HWND was created above and has not been shown or published.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return Err(err);
        }
    };

    let ctx = Box::new(OverlayWindowCtx {
        state: Rc::clone(state),
        stack,
        source: snapshot,
        snapshot_gpu: Some(snapshot_gpu),
        failure: None,
    });
    let ctx_ptr = Box::into_raw(ctx);

    // SAFETY: Store per-window overlay context; reclaimed explicitly below after DestroyWindow.
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize) };

    // Present initial frozen frame before showing so there is zero flash.
    render_overlay_frame(hwnd);
    // SAFETY: The context is owned by this modal window until cleanup.
    if unsafe { (*ctx_ptr).failure.is_some() } {
        let err = unsafe { (*ctx_ptr).failure.take().expect("recorded failure") };
        cleanup_overlay_ctx(hwnd, ctx_ptr);
        return Err(err);
    }

    // SAFETY: Show and focus overlay window so `Esc` and mode shortcuts work immediately.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }

    let mut msg = MSG::default();
    loop {
        // SAFETY: Retrieves messages for the UI thread until `WM_QUIT`.
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        match r.0 {
            -1 => {
                cleanup_overlay_ctx(hwnd, ctx_ptr);
                return Err(AppError::last_win32("GetMessageW(overlay)"));
            }
            0 => break,
            _ => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }

    // SAFETY: The context remains owned by this function until cleanup.
    let failure = unsafe { (*ctx_ptr).failure.take() };
    cleanup_overlay_ctx(hwnd, ctx_ptr);
    if let Some(err) = failure {
        return Err(err);
    }
    let outcome = state
        .borrow_mut()
        .outcome
        .take()
        .unwrap_or(OverlayOutcome::Cancelled);
    Ok(outcome)
}

fn cleanup_overlay_ctx(hwnd: HWND, ctx_ptr: *mut OverlayWindowCtx) {
    // SAFETY: Clear pointer before destroying HWND and dropping graphics resources in order.
    unsafe {
        SetWindowLongPtrW(
            hwnd,
            GWLP_USERDATA,
            ptr::null_mut::<OverlayWindowCtx>() as isize,
        );
        if windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)).as_bool() {
            let _ = DestroyWindow(hwnd);
        }
        if !ctx_ptr.is_null() {
            let mut ctx = Box::from_raw(ctx_ptr);
            ctx.snapshot_gpu.take();
            ctx.stack.shutdown();
        }
    }
}

fn render_overlay_frame(hwnd: HWND) {
    // SAFETY: UI-thread access to `OverlayWindowCtx`.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayWindowCtx;
    let Some(ctx) = (unsafe { ptr.as_mut() }) else {
        return;
    };

    if ctx.failure.is_some() {
        return;
    }
    let state = ctx.state.borrow();
    let highlight_rect = state.active_rect_local();
    let freeform_pts = if state.mode == SelectionMode::Freeform && !state.freeform_points.is_empty()
    {
        state.freeform_points.as_slice()
    } else {
        &[]
    };

    let params = OverlayDrawParams {
        mode: state.mode,
        active_dpi: state.active_monitor.dpi,
        active_monitor_local: state
            .screen_rect_to_local_clamped(state.active_monitor.bounds_px)
            .unwrap_or(RectPx::new(
                0,
                0,
                state.desktop_rect.width,
                state.desktop_rect.height,
            )),
        highlight_rect,
        show_handles: state.mode == SelectionMode::Rectangular && highlight_rect.is_some(),
        freeform_points: freeform_pts,
        toolbar: &state.toolbar,
        hovered_button: state.hovered_button,
        dim_color: D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.48,
        },
        accent_color: D2D1_COLOR_F {
            r: 0.376,
            g: 0.804,
            b: 1.0,
            a: 1.0,
        },
    };
    let mut result = match ctx.snapshot_gpu.as_ref() {
        Some(bitmap) => ctx.stack.present_overlay_frame(bitmap, &params),
        None => Err(AppError::message("overlay", "missing GPU snapshot")),
    };
    if let Err(err) = &result
        && (crate::gfx::d2d::is_recreate_target_error(err)
            || err
                .hresult()
                .is_some_and(crate::gfx::device::is_device_lost_hresult))
    {
        log_warn!("overlay graphics lost ({err}); restoring frozen desktop");
        ctx.snapshot_gpu = None;
        result = (|| {
            ctx.stack.recreate_all(
                SizePx::new(state.desktop_rect.width, state.desktop_rect.height),
                state.active_monitor.dpi,
            )?;
            ctx.snapshot_gpu = Some(ctx.stack.create_desktop_bitmap(&ctx.source)?);
            ctx.stack.present_overlay_frame(
                ctx.snapshot_gpu.as_ref().expect("uploaded snapshot"),
                &params,
            )
        })();
    }
    if let Err(err) = result {
        ctx.failure = Some(err);
        // SAFETY: End the modal loop and return the graphics error to the capture caller.
        unsafe { PostQuitMessage(0) };
    }
}

fn finish_overlay_if_decided(hwnd: HWND) {
    // SAFETY: UI-thread access.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayWindowCtx;
    let decided = unsafe { ptr.as_ref() }.is_some_and(|ctx| ctx.state.borrow().outcome.is_some());
    if decided {
        // SAFETY: Exits the modal overlay message loop cleanly.
        unsafe { PostQuitMessage(0) };
    }
}

fn overlay_mouse_point(hwnd: HWND, lparam: LPARAM) -> PointPx {
    // Mouse message coordinates are signed 16-bit values. Use screen coordinates
    // for desktops wider or taller than that range.
    // SAFETY: The window owns its context until modal cleanup on this thread.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const OverlayWindowCtx;
    if let (Some(ctx), Some(pos)) = (unsafe { ptr.as_ref() }, current_cursor_pos()) {
        let desktop = ctx.state.borrow().desktop_rect;
        if desktop.width > i16::MAX as u32 || desktop.height > i16::MAX as u32 {
            return PointPx::new(
                pos.x.saturating_sub(desktop.x),
                pos.y.saturating_sub(desktop.y),
            );
        }
    }
    PointPx::new(
        i32::from((lparam.0 as u16) as i16),
        i32::from(((lparam.0 >> 16) as u16) as i16),
    )
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            // The frozen pixels and selection coordinates belong to the old layout.
            // Do not apply the suggested DPI rectangle to the spanning overlay.
            // SAFETY: The context is owned by the modal overlay on this thread.
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayWindowCtx;
            if let Some(ctx) = unsafe { ptr.as_mut() } {
                ctx.failure = Some(AppError::message(
                    "selection",
                    "display configuration changed; take a new screenshot",
                ));
                unsafe { PostQuitMessage(0) };
            }
            LRESULT(0)
        }
        WM_NCCREATE => {
            let create = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
            let _ = create;
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            render_overlay_frame(hwnd);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let point = overlay_mouse_point(hwnd, lparam);
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayWindowCtx;
            let dirty = unsafe { ptr.as_ref() }
                .is_some_and(|ctx| ctx.state.borrow_mut().on_mouse_move(point));
            if dirty {
                render_overlay_frame(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let point = overlay_mouse_point(hwnd, lparam);
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayWindowCtx;
            if let Some(ctx) = unsafe { ptr.as_ref() } {
                let capture = ctx.state.borrow_mut().on_left_down(point);
                if capture {
                    unsafe { SetCapture(hwnd) };
                }
                render_overlay_frame(hwnd);
                finish_overlay_if_decided(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let point = overlay_mouse_point(hwnd, lparam);
            unsafe {
                let _ = ReleaseCapture();
            }
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayWindowCtx;
            if let Some(ctx) = unsafe { ptr.as_ref() } {
                ctx.state.borrow_mut().on_left_up(point);
                render_overlay_frame(hwnd);
                finish_overlay_if_decided(hwnd);
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayWindowCtx;
            if let Some(ctx) = unsafe { ptr.as_ref() } {
                ctx.state.borrow_mut().on_cancel();
                finish_overlay_if_decided(hwnd);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayWindowCtx;
            if let Some(ctx) = unsafe { ptr.as_ref() } {
                let _ = unsafe { GetKeyState(0) };
                let mut state = ctx.state.borrow_mut();
                if vk == VK_ESCAPE.0 {
                    state.on_cancel();
                } else if vk == VK_1.0 || vk == VK_R.0 {
                    state.set_mode(SelectionMode::Rectangular);
                } else if vk == VK_2.0 || vk == VK_F.0 {
                    state.set_mode(SelectionMode::Freeform);
                } else if vk == VK_3.0 || vk == VK_W.0 {
                    state.set_mode(SelectionMode::Window);
                } else if vk == VK_4.0 || vk == VK_S.0 {
                    state.set_mode(SelectionMode::Fullscreen);
                } else if vk == VK_RETURN.0 {
                    state.on_confirm_key();
                }
                drop(state);
                render_overlay_frame(hwnd);
                finish_overlay_if_decided(hwnd);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayWindowCtx;
            if let Some(ctx) = unsafe { ptr.as_ref() } {
                ctx.state.borrow_mut().on_cancel();
            }
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_DESTROY | WM_NCDESTROY => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn current_cursor_pos() -> Option<POINT> {
    let mut pt = POINT::default();
    // SAFETY: `pt` is writable.
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Some(pt)
    } else {
        None
    }
}

fn monitor_at_point(monitors: &[MonitorRect], x: i32, y: i32) -> Option<MonitorRect> {
    monitors
        .iter()
        .copied()
        .find(|m| point_in_rect(x, y, m.bounds_px))
}

fn point_in_rect(x: i32, y: i32, rect: RectPx) -> bool {
    let xi = x as i64;
    let yi = y as i64;
    xi >= rect.x as i64 && xi < rect.right() && yi >= rect.y as i64 && yi < rect.bottom()
}

fn normalize_rect(a: PointPx, b: PointPx, desktop: RectPx) -> Option<RectPx> {
    let left = a.x.min(b.x).max(0);
    let top = a.y.min(b.y).max(0);
    let right = a.x.max(b.x).min(desktop.width as i32);
    let bottom = a.y.max(b.y).min(desktop.height as i32);
    if right <= left || bottom <= top {
        return None;
    }
    Some(RectPx::new(
        left,
        top,
        (right - left) as u32,
        (bottom - top) as u32,
    ))
}

fn should_append_freeform_point(points: &[PointPx], next: PointPx) -> bool {
    match points.last() {
        None => true,
        Some(prev) => {
            let dx = i64::from(next.x) - i64::from(prev.x);
            let dy = i64::from(next.y) - i64::from(prev.y);
            dx.abs() >= 2 || dy.abs() >= 2
        }
    }
}

fn polygon_bounds(points: &[PointPx]) -> Option<RectPx> {
    if points.is_empty() {
        return None;
    }
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for p in points {
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    Some(RectPx::new(
        min_x,
        min_y,
        (max_x - min_x + 1).max(0) as u32,
        (max_y - min_y + 1).max(0) as u32,
    ))
}

/// Convenience helper returning the backend used if an overlay capture is requested in tests.
pub fn backend_for_mode(mode: SelectionMode) -> CaptureBackend {
    match mode {
        SelectionMode::Window => CaptureBackend::WgcWindow,
        SelectionMode::Rectangular | SelectionMode::Freeform | SelectionMode::Fullscreen => {
            CaptureBackend::Gdi
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_monitor_state(mode: SelectionMode) -> OverlayState {
        let desktop = RectPx::new(-1920, 0, 4480, 1440);
        let mon_left = MonitorRect {
            bounds_px: RectPx::new(-1920, 0, 1920, 1080),
            dpi: 96,
        };
        let mon_right = MonitorRect {
            bounds_px: RectPx::new(0, 0, 2560, 1440),
            dpi: 120,
        };
        let win = WindowTarget {
            hwnd: HWND(std::ptr::null_mut()),
            title: "Test".to_owned(),
            bounds_px: RectPx::new(100, 100, 600, 400),
            z_order: 0,
        };
        OverlayState::new(
            desktop,
            vec![mon_left, mon_right],
            mon_right,
            vec![win],
            mode,
            PointPx::new(2200, 300),
        )
    }

    #[test]
    fn rectangular_mode_drags_normalizes_and_resolves_crop() {
        let mut state = two_monitor_state(SelectionMode::Rectangular);
        assert!(state.on_left_down(PointPx::new(2500, 400)));
        assert!(state.on_mouse_move(PointPx::new(2100, 200)));
        assert_eq!(
            state.active_rect_local(),
            Some(RectPx::new(2100, 200, 400, 200))
        );
        state.on_left_up(PointPx::new(2100, 200));
        assert_eq!(
            state.outcome,
            Some(OverlayOutcome::CropRect(RectPx::new(2100, 200, 400, 200)))
        );
    }

    #[test]
    fn freeform_mode_records_path_and_produces_polygon_outcome() {
        let mut state = two_monitor_state(SelectionMode::Freeform);
        assert!(state.on_left_down(PointPx::new(2100, 200)));
        state.on_mouse_move(PointPx::new(2200, 200));
        state.on_mouse_move(PointPx::new(2200, 300));
        state.on_left_up(PointPx::new(2100, 300));
        match state.outcome {
            Some(OverlayOutcome::CropPolygon(pts)) => assert!(pts.len() >= 3),
            other => panic!("expected CropPolygon, got {other:?}"),
        }
    }

    #[test]
    fn rectangular_selection_clamps_to_desktop_and_cancels() {
        let mut state = two_monitor_state(SelectionMode::Rectangular);
        state.on_left_down(PointPx::new(100, 100));
        state.on_mouse_move(PointPx::new(-50, 1600));
        state.on_left_up(PointPx::new(-50, 1600));
        assert_eq!(
            state.active_rect_local(),
            Some(RectPx::new(0, 100, 100, 1340))
        );
        state.outcome = None;
        state.on_cancel();
        assert_eq!(state.outcome, Some(OverlayOutcome::Cancelled));
    }

    #[test]
    fn window_mode_highlights_and_selects_frontmost_window_with_negative_origin() {
        let mut state = two_monitor_state(SelectionMode::Window);
        // Screen (200, 200) -> local (2120, 200) inside window at screen (100, 100, 600x400).
        state.on_mouse_move(PointPx::new(2120, 200));
        assert_eq!(state.hovered_window, Some(0));
        assert_eq!(
            state.active_rect_local(),
            Some(RectPx::new(2020, 100, 600, 400))
        );
        state.on_left_down(PointPx::new(2120, 200));
        assert!(matches!(
            state.outcome,
            Some(OverlayOutcome::CaptureWindow(_))
        ));
    }

    #[test]
    fn fullscreen_mode_switches_monitors_and_scales_toolbar_by_dpi() {
        let mut state = two_monitor_state(SelectionMode::Fullscreen);
        assert_eq!(state.active_monitor.dpi, 120);
        // Move to left negative-coordinate monitor (screen -500, 300 -> local 1420, 300).
        state.on_mouse_move(PointPx::new(1420, 300));
        assert_eq!(state.active_monitor.dpi, 96);
        state.on_left_down(PointPx::new(1420, 300));
        assert_eq!(
            state.outcome,
            Some(OverlayOutcome::CropRect(RectPx::new(0, 0, 1920, 1080)))
        );
    }

    #[test]
    fn toolbar_hit_test_tracks_monitor_dpi_after_crossing() {
        let mut state = two_monitor_state(SelectionMode::Rectangular);
        let high_dpi_button_width = state.toolbar.button_rects[0].1.width;
        state.on_mouse_move(PointPx::new(1420, 300));
        let (_, button) = state.toolbar.button_rects[2];
        assert!(button.width < high_dpi_button_width);
        state.on_left_down(PointPx::new(button.x + 2, button.y + 2));
        assert_eq!(state.mode, SelectionMode::Window);
        state.on_mouse_move(PointPx::new(2200, 300));
        assert_eq!(state.active_monitor.dpi, 120);
        assert_eq!(state.toolbar.button_rects[0].1.width, high_dpi_button_width);
    }

    #[test]
    fn toolbar_switches_mode_and_cancels() {
        let mut state = two_monitor_state(SelectionMode::Rectangular);
        let (_, win_btn) = state.toolbar.button_rects[2];
        state.on_left_down(PointPx::new(win_btn.x + 4, win_btn.y + 4));
        assert_eq!(state.mode, SelectionMode::Window);
        assert!(state.outcome.is_none());

        let (_, cancel_btn) = state.toolbar.button_rects[4];
        state.on_left_down(PointPx::new(cancel_btn.x + 4, cancel_btn.y + 4));
        assert!(matches!(state.outcome, Some(OverlayOutcome::Cancelled)));
    }
}
