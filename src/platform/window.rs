//! Native Win32 window lifecycle, custom non-client title bar, input, and message loop.

use std::ptr;

use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HBRUSH, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, ScreenToClient, UpdateWindow, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CONTROL, VK_ESCAPE, VK_LEFT, VK_N, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::WM_HOTKEY;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetClientRect, GetMessageW, GetWindowLongPtrW, GetWindowRect, HTBOTTOM,
    HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
    HTTOPRIGHT, IDC_ARROW, IDI_APPLICATION, IsWindow, IsZoomed, LoadCursorW, LoadIconW, MINMAXINFO,
    MSG, NCCALCSIZE_PARAMS, PostQuitMessage, RegisterClassExW, SIZE_MAXIMIZED, SIZE_MINIMIZED,
    SM_CXFRAME, SM_CXPADDEDBORDER, SM_CYFRAME, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WA_INACTIVE, WM_ACTIVATE,
    WM_CAPTURECHANGED, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO,
    WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCALCSIZE,
    WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS,
    WM_SIZE, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};
use windows::core::PCWSTR;

use crate::error::{AppError, Result};
use crate::log_debug;
use crate::platform::dpi::{SizePx, dip_to_px, px_to_dip_f32, system_dpi, window_dpi};
use crate::platform::resident::{self, ResidentAction};
use crate::ui::{ChromeAction, HitZone, RESIZE_BORDER_DIP, WindowChrome};

const APP_ICON_RESOURCE_ID: usize = 1;

/// Lifecycle events emitted by the native window to the owning application.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowEvent {
    Resized { size_px: SizePx, minimized: bool },
    DpiChanged { dpi: u32, size_px: SizePx },
    Paint,
    RequestCapture,
    PointerDown { x: f32, y: f32 },
    PointerMove { x: f32, y: f32 },
    PointerUp { x: f32, y: f32 },
    CaptureLost,
    PanDown { x: f32, y: f32 },
    PanUp,
    EditorKey { vk: u16, control: bool, shift: bool },
    Hotkey(i32),
    ExportReady,
    CloseRequested,
    Resident(ResidentAction),
    Closing,
}

/// Configuration for creating the native top-level window.
pub struct WindowConfig<'a> {
    pub class_name: &'a str,
    pub title: &'a str,
    pub client_width_dip: i32,
    pub client_height_dip: i32,
    pub min_client_width_dip: i32,
    pub min_client_height_dip: i32,
}

type EventCallback = Box<dyn FnMut(WindowEvent, &WindowChrome)>;

/// Per-window state owned by the HWND via `GWLP_USERDATA` and dropped on `WM_NCDESTROY`.
struct WindowState {
    dpi: u32,
    client_size_px: SizePx,
    min_client_width_dip: i32,
    min_client_height_dip: i32,
    minimized: bool,
    tracking_mouse: bool,
    chrome: WindowChrome,
    on_event: Option<EventCallback>,
}

/// Owned handle to the native top-level Win32 window.
pub struct MainWindow {
    hwnd: HWND,
    dpi: u32,
    client_size_px: SizePx,
}

impl MainWindow {
    /// Registers the window class and creates a custom-chrome top-level window sized in physical
    /// pixels for the initial DPI (Per-Monitor-V2 aware).
    pub fn create(config: &WindowConfig<'_>, on_event: Option<EventCallback>) -> Result<Self> {
        let class_name_wide = to_wide_null(config.class_name);
        let title_wide = to_wide_null(config.title);
        let style = WS_OVERLAPPEDWINDOW;
        // `WS_EX_NOREDIRECTIONBITMAP` disables the GDI redirection surface so DirectComposition
        // owns the entire client area cleanly without flicker or wasted memory.
        let ex_style = WS_EX_NOREDIRECTIONBITMAP;

        // SAFETY: Passing `None` returns the current process module handle.
        let module = unsafe { GetModuleHandleW(None) }
            .map_err(|e| AppError::win32("GetModuleHandleW", e))?;
        let hinstance: HINSTANCE = module.into();

        // Load embedded icon (resource ID 1); fall back to stock application icon.
        // SAFETY: `MAKEINTRESOURCEW(1)` and `IDI_APPLICATION` are valid icon resource IDs.
        let icon =
            unsafe { LoadIconW(Some(hinstance), PCWSTR(APP_ICON_RESOURCE_ID as *const u16)) }
                .or_else(|_| unsafe { LoadIconW(None, IDI_APPLICATION) })
                .map_err(|e| AppError::win32("LoadIconW", e))?;

        // SAFETY: `IDC_ARROW` is a valid predefined system cursor.
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }
            .map_err(|e| AppError::win32("LoadCursorW", e))?;

        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: hinstance,
            hIcon: icon,
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszClassName: PCWSTR::from_raw(class_name_wide.as_ptr()),
            hIconSm: icon,
            ..Default::default()
        };

        // SAFETY: `wc` is fully initialized with valid strings and handles.
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 {
            let err = AppError::last_win32("RegisterClassExW");
            let already_exists = ERROR_CLASS_ALREADY_EXISTS.to_hresult();
            if err.hresult() != Some(already_exists) {
                return Err(err);
            }
        }

        let initial_dpi = system_dpi();
        let initial_w = dip_to_px(config.client_width_dip, initial_dpi).max(1);
        let initial_h = dip_to_px(config.client_height_dip, initial_dpi).max(1);

        // Ownership handoff via stack-local `Option<Box<WindowState>>`:
        // `WM_NCCREATE` takes the box and stores it in `GWLP_USERDATA`; `WM_NCDESTROY` drops it.
        let mut pending_state = Some(Box::new(WindowState {
            dpi: initial_dpi,
            client_size_px: SizePx::new(initial_w as u32, initial_h as u32),
            min_client_width_dip: config.min_client_width_dip.max(1),
            min_client_height_dip: config.min_client_height_dip.max(1),
            minimized: false,
            tracking_mouse: false,
            chrome: WindowChrome::new(
                config.client_width_dip as f32,
                config.client_height_dip as f32,
            ),
            on_event,
        }));
        let pending_ptr: *mut Option<Box<WindowState>> = &mut pending_state;

        // With `WM_NCCALCSIZE` covering the full window rect when restored, initial outer
        // dimensions equal the desired client dimensions in physical pixels.
        // SAFETY: Valid class name, title, hinstance, and stack-local `pending_ptr`.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR::from_raw(class_name_wide.as_ptr()),
                PCWSTR::from_raw(title_wide.as_ptr()),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                initial_w,
                initial_h,
                None,
                None,
                Some(hinstance),
                Some(pending_ptr.cast()),
            )
        }
        .map_err(|e| AppError::win32("CreateWindowExW", e))?;

        // Extend DWM frame slightly into client area so Windows 10 preserves the drop shadow.
        let margins = MARGINS {
            cxLeftWidth: 1,
            cxRightWidth: 1,
            cyTopHeight: 1,
            cyBottomHeight: 1,
        };
        // SAFETY: `hwnd` is a valid top-level window and `margins` lives for the call.
        if let Err(err) = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) } {
            log_debug!("DwmExtendFrameIntoClientArea failed: {err}");
        }

        // Trigger initial `WM_NCCALCSIZE` so non-client frame removal takes effect immediately.
        // SAFETY: `hwnd` is valid.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }

        let actual_dpi = window_dpi(hwnd);
        if actual_dpi != initial_dpi {
            let adjusted_w = dip_to_px(config.client_width_dip, actual_dpi).max(1);
            let adjusted_h = dip_to_px(config.client_height_dip, actual_dpi).max(1);
            // SAFETY: `hwnd` is valid; update cached DPI and resize to actual monitor DPI.
            unsafe {
                if let Some(state) = get_window_state_mut(hwnd) {
                    state.dpi = actual_dpi;
                }
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    adjusted_w,
                    adjusted_h,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }

        let client_size_px = query_client_size_px(hwnd).unwrap_or_default();
        // SAFETY: Sync cached client size and chrome DIP dimensions with actual created rect.
        unsafe {
            if let Some(state) = get_window_state_mut(hwnd) {
                state.client_size_px = client_size_px;
                state.chrome.set_size_dip(
                    px_to_dip_f32(client_size_px.width as i32, actual_dpi),
                    px_to_dip_f32(client_size_px.height as i32, actual_dpi),
                );
                state.chrome.set_maximized(IsZoomed(hwnd).as_bool());
            }
        }

        Ok(Self {
            hwnd,
            dpi: actual_dpi,
            client_size_px,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Centers the hidden editor window in the work area of the monitor containing a capture.
    pub fn center_on_capture(hwnd: HWND, point: POINT) -> Result<()> {
        // SAFETY: MonitorFromPoint accepts physical screen coordinates and chooses the nearest
        // monitor if a topology change leaves the captured point outside every current monitor.
        let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
        if monitor.is_invalid() {
            return Err(AppError::last_win32("find capture monitor"));
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` has the required size and is writable for the API call.
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return Err(AppError::last_win32("get capture monitor work area"));
        }
        let mut rect = RECT::default();
        // SAFETY: `self.hwnd` is the live owner window and `rect` is writable.
        unsafe { GetWindowRect(hwnd, &mut rect) }
            .map_err(|e| AppError::win32("get editor window bounds", e))?;

        let work = info.rcWork;
        let work_width = (work.right - work.left).max(1);
        let work_height = (work.bottom - work.top).max(1);
        let width = (rect.right - rect.left).max(1).min(work_width);
        let height = (rect.bottom - rect.top).max(1).min(work_height);
        let x = work.left + (work_width - width) / 2;
        let y = work.top + (work_height - height) / 2;
        // SAFETY: Moving the hidden HWND preserves the current size when it fits and clamps it to
        // the work area otherwise. Per-monitor DPI changes are handled by the normal WM_DPICHANGED
        // path when the window is shown on the target monitor.
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                x,
                y,
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .map_err(|e| AppError::win32("center editor window", e))?;
        }
        let mut adjusted = RECT::default();
        // SAFETY: The DPI-change handler may have accepted a suggested physical size; center that
        // final size again so it stays in the capture monitor's work area.
        unsafe { GetWindowRect(hwnd, &mut adjusted) }
            .map_err(|e| AppError::win32("get adjusted editor bounds", e))?;
        let adjusted_width = adjusted.right - adjusted.left;
        let adjusted_height = adjusted.bottom - adjusted.top;
        let x = work.left + (work_width - adjusted_width).max(0) / 2;
        let y = work.top + (work_height - adjusted_height).max(0) / 2;
        // SAFETY: The window is still hidden; this second move keeps the DPI-adjusted size.
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .map_err(|e| AppError::win32("recenter editor window", e))?;
        }
        Ok(())
    }

    pub fn dpi(&self) -> u32 {
        self.dpi
    }

    pub fn client_size_px(&self) -> SizePx {
        self.client_size_px
    }

    pub fn chrome_snapshot(&self) -> WindowChrome {
        // SAFETY: Called on the UI thread owning `self.hwnd`.
        unsafe {
            get_window_state_mut(self.hwnd)
                .map(|state| state.chrome.clone())
                .unwrap_or_default()
        }
    }

    pub fn show(&self) {
        // SAFETY: `self.hwnd` is a live window owned by this thread.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNORMAL);
            let _ = UpdateWindow(self.hwnd);
        }
    }

    pub fn hide(&self) {
        // SAFETY: `self.hwnd` is a live window owned by this thread.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

impl Drop for MainWindow {
    fn drop(&mut self) {
        // SAFETY: `IsWindow` validates handle liveness before `DestroyWindow`.
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

/// Runs the UI thread message loop until `WM_QUIT` is received.
pub fn run_message_loop() -> Result<i32> {
    let mut msg = MSG::default();

    loop {
        // SAFETY: `msg` is a valid mutable `MSG` pointer; passing `None` retrieves messages for
        // all windows on the calling thread.
        let result = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        match result.0 {
            -1 => return Err(AppError::last_win32("GetMessageW")),
            0 => return Ok(msg.wParam.0 as i32),
            _ => {
                // SAFETY: `msg` was just filled by `GetMessageW`.
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn signed_x_lparam(lparam: LPARAM) -> i32 {
    i32::from((lparam.0 as u16) as i16)
}

fn signed_y_lparam(lparam: LPARAM) -> i32 {
    i32::from(((lparam.0 >> 16) as u16) as i16)
}

fn query_client_size_px(hwnd: HWND) -> Option<SizePx> {
    let mut rect = RECT::default();
    // SAFETY: `hwnd` is valid and `rect` is writable.
    if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok() {
        Some(SizePx::new(
            (rect.right - rect.left).max(0) as u32,
            (rect.bottom - rect.top).max(0) as u32,
        ))
    } else {
        None
    }
}

fn request_repaint(hwnd: HWND) {
    // SAFETY: Schedules `WM_PAINT` without GDI background erase.
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn perform_chrome_action(hwnd: HWND, action: ChromeAction) {
    match action {
        ChromeAction::None => {}
        ChromeAction::Minimize => {
            log_debug!("title-bar minimize action");
            // SAFETY: `hwnd` is live on the calling thread.
            unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
        ChromeAction::ToggleMaximize => {
            // SAFETY: `hwnd` is live on the calling thread.
            unsafe {
                let cmd = if IsZoomed(hwnd).as_bool() {
                    log_debug!("title-bar restore action");
                    SW_RESTORE
                } else {
                    log_debug!("title-bar maximize action");
                    SW_MAXIMIZE
                };
                let _ = ShowWindow(hwnd, cmd);
            }
        }
        ChromeAction::Close => {
            log_debug!("title-bar close action");
            // SAFETY: Route through WM_CLOSE so pending edits are flushed before destruction.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(hwnd),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

/// # Safety
/// Must only be called on the UI thread owning `hwnd`. Returned reference must not alias across
/// re-entrant Win32 calls.
unsafe fn get_window_state_mut<'a>(hwnd: HWND) -> Option<&'a mut WindowState> {
    // SAFETY: Caller guarantees UI-thread access.
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowState;
    // SAFETY: Non-null pointer stored in `GWLP_USERDATA` points to a live `Box<WindowState>` until
    // cleared in `WM_NCDESTROY`.
    unsafe { state_ptr.as_mut() }
}

/// Dispatches a `WindowEvent` to the registered callback without holding a mutable borrow of
/// `WindowState` across the callback invocation.
///
/// # Safety
/// Must be called on the UI thread owning `hwnd`.
unsafe fn emit_event(hwnd: HWND, event: WindowEvent) {
    let (mut callback, chrome_snapshot) = {
        let Some(state) = (unsafe { get_window_state_mut(hwnd) }) else {
            return;
        };
        let Some(cb) = state.on_event.take() else {
            return;
        };
        (cb, state.chrome.clone())
    };

    callback(event, &chrome_snapshot);

    if let Some(state) = unsafe { get_window_state_mut(hwnd) } {
        state.on_event = Some(callback);
    }
}

fn hit_test_resize_border(client_pt: POINT, client_size_px: SizePx, border_px: i32) -> Option<u32> {
    let w = client_size_px.width as i32;
    let h = client_size_px.height as i32;
    let left = client_pt.x < border_px;
    let right = client_pt.x >= w - border_px;
    let top = client_pt.y < border_px;
    let bottom = client_pt.y >= h - border_px;

    match (top, bottom, left, right) {
        (true, _, true, _) => Some(HTTOPLEFT),
        (true, _, _, true) => Some(HTTOPRIGHT),
        (_, true, true, _) => Some(HTBOTTOMLEFT),
        (_, true, _, true) => Some(HTBOTTOMRIGHT),
        (true, _, _, _) => Some(HTTOP),
        (_, true, _, _) => Some(HTBOTTOM),
        (_, _, true, _) => Some(HTLEFT),
        (_, _, _, true) => Some(HTRIGHT),
        _ => None,
    }
}

/// Win32 window procedure for the custom-chrome native window.
///
/// # Safety
/// Invoked by Windows with valid window procedure arguments for our registered class.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            // SAFETY: For `WM_NCCREATE`, `lparam` points to a valid `CREATESTRUCTW` whose
            // `lpCreateParams` is our stack-local `*mut Option<Box<WindowState>>`.
            let create = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
            let pending_ptr = create.lpCreateParams as *mut Option<Box<WindowState>>;
            if let Some(pending) = unsafe { pending_ptr.as_mut() }
                && let Some(state) = pending.take()
            {
                let raw = Box::into_raw(state);
                // SAFETY: Stores ownership of `WindowState` until `WM_NCDESTROY`.
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) };
            }
            // SAFETY: Forward to default window procedure to complete creation.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_NCCALCSIZE => {
            if wparam.0 == 0 {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }

            // SAFETY: When `wparam != 0`, `lparam` points to a valid mutable `NCCALCSIZE_PARAMS`.
            let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
            // SAFETY: `hwnd` is valid.
            let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
            if maximized {
                let dpi = window_dpi(hwnd);
                // SAFETY: `GetSystemMetricsForDpi` is available on Windows 10 1607+.
                let frame_x = unsafe {
                    GetSystemMetricsForDpi(SM_CXFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
                };
                let frame_y = unsafe {
                    GetSystemMetricsForDpi(SM_CYFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
                };
                params.rgrc[0].left += frame_x;
                params.rgrc[0].top += frame_y;
                params.rgrc[0].right -= frame_x;
                params.rgrc[0].bottom -= frame_y;
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let mut client_pt = POINT {
                x: signed_x_lparam(lparam),
                y: signed_y_lparam(lparam),
            };
            // SAFETY: `hwnd` is valid and `client_pt` is writable.
            let _ = unsafe { ScreenToClient(hwnd, &mut client_pt) };

            let Some(state) = (unsafe { get_window_state_mut(hwnd) }) else {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            };

            let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
            if !maximized {
                let border_px = dip_to_px(RESIZE_BORDER_DIP as i32, state.dpi).max(4);
                if let Some(hit) =
                    hit_test_resize_border(client_pt, state.client_size_px, border_px)
                {
                    return LRESULT(hit as isize);
                }
            }

            let x_dip = px_to_dip_f32(client_pt.x, state.dpi);
            let y_dip = px_to_dip_f32(client_pt.y, state.dpi);
            match state.chrome.hit_test(x_dip, y_dip) {
                HitZone::Caption => LRESULT(HTCAPTION as isize),
                HitZone::CaptionButton(_) | HitZone::Client => LRESULT(HTCLIENT as isize),
            }
        }
        WM_GETMINMAXINFO => {
            // Note: `WM_GETMINMAXINFO` can arrive before `WM_NCCREATE`, when state is null.
            let Some(state) = (unsafe { get_window_state_mut(hwnd) }) else {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            };
            let dpi = window_dpi(hwnd);
            // With full-window custom client area, outer track size equals min client size.
            let min_w = dip_to_px(state.min_client_width_dip, dpi).max(1);
            let min_h = dip_to_px(state.min_client_height_dip, dpi).max(1);
            // SAFETY: For `WM_GETMINMAXINFO`, `lparam` points to a valid mutable `MINMAXINFO`.
            let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize.x = min_w;
            info.ptMinTrackSize.y = min_h;
            LRESULT(0)
        }
        WM_SIZE => {
            let width = (lparam.0 & 0xFFFF) as u32;
            let height = ((lparam.0 >> 16) & 0xFFFF) as u32;
            let size_px = SizePx::new(width, height);
            let minimized = wparam.0 as u32 == SIZE_MINIMIZED;
            let maximized = wparam.0 as u32 == SIZE_MAXIMIZED;

            if let Some(state) = unsafe { get_window_state_mut(hwnd) } {
                state.client_size_px = size_px;
                state.minimized = minimized;
                state.chrome.set_maximized(maximized);
                if !minimized {
                    state.chrome.set_size_dip(
                        px_to_dip_f32(width as i32, state.dpi),
                        px_to_dip_f32(height as i32, state.dpi),
                    );
                }
            }

            // SAFETY: UI-thread dispatch.
            unsafe { emit_event(hwnd, WindowEvent::Resized { size_px, minimized }) };
            request_repaint(hwnd);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            // SAFETY: For `WM_DPICHANGED`, `lparam` points to the suggested physical-pixel `RECT`.
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            // SAFETY: Applies the system-suggested physical-pixel bounds for the new DPI.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }

            let size_px = query_client_size_px(hwnd).unwrap_or_default();
            if let Some(state) = unsafe { get_window_state_mut(hwnd) } {
                state.dpi = new_dpi;
                state.client_size_px = size_px;
                state.chrome.set_size_dip(
                    px_to_dip_f32(size_px.width as i32, new_dpi),
                    px_to_dip_f32(size_px.height as i32, new_dpi),
                );
                state
                    .chrome
                    .set_maximized(unsafe { IsZoomed(hwnd) }.as_bool());
            }

            // SAFETY: UI-thread dispatch.
            unsafe {
                emit_event(
                    hwnd,
                    WindowEvent::DpiChanged {
                        dpi: new_dpi,
                        size_px,
                    },
                );
            }
            request_repaint(hwnd);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
            let dirty = unsafe { get_window_state_mut(hwnd) }
                .is_some_and(|state| state.chrome.set_active(active));
            if dirty {
                request_repaint(hwnd);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_SETFOCUS => {
            log_debug!("window gained keyboard focus");
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            log_debug!("window lost keyboard focus");
            let dirty = unsafe { get_window_state_mut(hwnd) }
                .is_some_and(|state| state.chrome.on_capture_lost() || state.chrome.on_escape());
            if dirty {
                request_repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x_px = signed_x_lparam(lparam);
            let y_px = signed_y_lparam(lparam);
            let (dirty, need_track) = if let Some(state) = unsafe { get_window_state_mut(hwnd) } {
                let x_dip = px_to_dip_f32(x_px, state.dpi);
                let y_dip = px_to_dip_f32(y_px, state.dpi);
                let dirty = state.chrome.on_mouse_move(x_dip, y_dip);
                let need_track = !state.tracking_mouse;
                if need_track {
                    state.tracking_mouse = true;
                }
                (dirty, need_track)
            } else {
                (false, false)
            };

            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: `tme` is fully initialized with a live `hwnd`.
                if unsafe { TrackMouseEvent(&mut tme) }.is_err()
                    && let Some(state) = unsafe { get_window_state_mut(hwnd) }
                {
                    state.tracking_mouse = false;
                }
            }

            if dirty {
                request_repaint(hwnd);
            }
            if let Some(dpi) = unsafe { get_window_state_mut(hwnd) }.map(|s| s.dpi) {
                unsafe {
                    emit_event(
                        hwnd,
                        WindowEvent::PointerMove {
                            x: px_to_dip_f32(x_px, dpi),
                            y: px_to_dip_f32(y_px, dpi),
                        },
                    )
                };
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let dirty = if let Some(state) = unsafe { get_window_state_mut(hwnd) } {
                state.tracking_mouse = false;
                state.chrome.on_mouse_leave()
            } else {
                false
            };
            if dirty {
                request_repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            // Ensure clicking the custom client area focuses the window for keyboard navigation.
            // SAFETY: `hwnd` is live on the calling thread.
            unsafe {
                let _ = SetFocus(Some(hwnd));
            }
            let x_px = signed_x_lparam(lparam);
            let y_px = signed_y_lparam(lparam);
            let (dirty, capture) = if let Some(state) = unsafe { get_window_state_mut(hwnd) } {
                let x_dip = px_to_dip_f32(x_px, state.dpi);
                let y_dip = px_to_dip_f32(y_px, state.dpi);
                state.chrome.on_mouse_down(x_dip, y_dip)
            } else {
                (false, false)
            };
            let body_dpi = unsafe { get_window_state_mut(hwnd) }
                .map(|s| s.dpi)
                .filter(|&dpi| px_to_dip_f32(y_px, dpi) >= crate::ui::TITLE_BAR_HEIGHT_DIP);
            if capture || body_dpi.is_some() {
                // SAFETY: Balances with `ReleaseCapture` on `WM_LBUTTONUP` / `WM_CAPTURECHANGED`.
                unsafe { SetCapture(hwnd) };
            }
            if let Some(dpi) = body_dpi {
                unsafe {
                    emit_event(
                        hwnd,
                        WindowEvent::PointerDown {
                            x: px_to_dip_f32(x_px, dpi),
                            y: px_to_dip_f32(y_px, dpi),
                        },
                    )
                };
            }
            if dirty {
                request_repaint(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x_px = signed_x_lparam(lparam);
            let y_px = signed_y_lparam(lparam);
            let (dirty, action) = if let Some(state) = unsafe { get_window_state_mut(hwnd) } {
                let x_dip = px_to_dip_f32(x_px, state.dpi);
                let y_dip = px_to_dip_f32(y_px, state.dpi);
                state.chrome.on_mouse_up(x_dip, y_dip)
            } else {
                (false, ChromeAction::None)
            };
            if let Some(dpi) = unsafe { get_window_state_mut(hwnd) }.map(|s| s.dpi) {
                unsafe {
                    emit_event(
                        hwnd,
                        WindowEvent::PointerUp {
                            x: px_to_dip_f32(x_px, dpi),
                            y: px_to_dip_f32(y_px, dpi),
                        },
                    )
                };
            }
            // SAFETY: Release capture if held by this window.
            unsafe {
                let _ = ReleaseCapture();
            }
            if dirty {
                request_repaint(hwnd);
            }
            perform_chrome_action(hwnd, action);
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            let dirty = unsafe { get_window_state_mut(hwnd) }
                .is_some_and(|state| state.chrome.on_capture_lost());
            if dirty {
                request_repaint(hwnd);
            }
            unsafe { emit_event(hwnd, WindowEvent::CaptureLost) };
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let x = signed_x_lparam(lparam);
            let y = signed_y_lparam(lparam);
            if let Some(dpi) = unsafe { get_window_state_mut(hwnd) }.map(|s| s.dpi)
                && px_to_dip_f32(y, dpi) >= crate::ui::TITLE_BAR_HEIGHT_DIP
            {
                unsafe {
                    SetCapture(hwnd);
                    emit_event(
                        hwnd,
                        WindowEvent::PanDown {
                            x: px_to_dip_f32(x, dpi),
                            y: px_to_dip_f32(y, dpi),
                        },
                    );
                }
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_RBUTTONUP => {
            unsafe {
                emit_event(hwnd, WindowEvent::PanUp);
                let _ = ReleaseCapture();
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            unsafe { emit_event(hwnd, WindowEvent::Hotkey(wparam.0 as i32)) };
            LRESULT(0)
        }
        resident::CONTROL_MESSAGE => {
            if wparam.0 == 3 {
                crate::platform::activation_log::record(
                    "activation_request_received",
                    "action=settings",
                );
                if crate::settings_ui::activate_existing() {
                    crate::platform::activation_log::record(
                        "activation_request_routed_to_existing_dialog",
                        "action=settings",
                    );
                    return LRESULT(0);
                }
                unsafe { emit_event(hwnd, WindowEvent::Resident(ResidentAction::Settings)) };
            } else {
                crate::platform::activation_log::record(
                    "activation_request_rejected",
                    "reason=unknown_action",
                );
            }
            LRESULT(0)
        }
        crate::io::WORK_READY => {
            unsafe { emit_event(hwnd, WindowEvent::ExportReady) };
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let control = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
            if (control && vk <= 127 && b"ZYSC".contains(&(vk as u8))) || vk == 0x71 {
                let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
                unsafe { emit_event(hwnd, WindowEvent::EditorKey { vk, control, shift }) };
                return LRESULT(0);
            }
            let (dirty, action) = if let Some(state) = unsafe { get_window_state_mut(hwnd) } {
                if vk == VK_TAB.0 {
                    // SAFETY: Reads synchronous keyboard shift state for `Shift+Tab`.
                    let shift_down = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
                    log_debug!("keyboard Tab navigation (reverse={shift_down})");
                    (state.chrome.on_tab(shift_down), ChromeAction::None)
                } else if vk == VK_LEFT.0 {
                    (state.chrome.on_arrow_x(-1), ChromeAction::None)
                } else if vk == VK_RIGHT.0 {
                    (state.chrome.on_arrow_x(1), ChromeAction::None)
                } else if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
                    let act = state.chrome.on_activate_focused();
                    (act != ChromeAction::None, act)
                } else if vk == VK_ESCAPE.0 {
                    (state.chrome.on_escape(), ChromeAction::None)
                } else if vk == VK_N.0 {
                    // Emit capture request so user can launch the selection overlay directly.
                    unsafe { emit_event(hwnd, WindowEvent::RequestCapture) };
                    return LRESULT(0);
                } else {
                    (false, ChromeAction::None)
                }
            } else {
                (false, ChromeAction::None)
            };

            if dirty {
                request_repaint(hwnd);
            }
            perform_chrome_action(hwnd, action);
            if dirty || action != ChromeAction::None {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_ERASEBKGND => {
            // DirectComposition owns the client surface; suppress GDI background erasure.
            LRESULT(1)
        }
        WM_PAINT => {
            // SAFETY: Validate client region; presentation is performed via Direct2D/DComp.
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            // SAFETY: UI-thread dispatch.
            unsafe { emit_event(hwnd, WindowEvent::Paint) };
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe { emit_event(hwnd, WindowEvent::CloseRequested) };
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: Signals `run_message_loop` to terminate cleanly with exit code 0.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // SAFETY: Clears and reclaims the `WindowState` stored in `WM_NCCREATE`.
            let state_ptr = unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr::null_mut::<WindowState>() as isize)
            } as *mut WindowState;
            if !state_ptr.is_null() {
                drop(unsafe { Box::from_raw(state_ptr) });
            }
            // SAFETY: Forward to default cleanup.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => {
            // SAFETY: Standard default handling for unprocessed messages.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_signed_lparam_coordinates() {
        let lp = LPARAM((((-12i16 as u16) as isize) & 0xFFFF) | (((340i16 as u16) as isize) << 16));
        assert_eq!(signed_x_lparam(lp), -12);
        assert_eq!(signed_y_lparam(lp), 340);
    }

    #[test]
    fn hit_tests_resize_borders_and_corners() {
        let sz = SizePx::new(800, 500);
        assert_eq!(
            hit_test_resize_border(POINT { x: 2, y: 2 }, sz, 6),
            Some(HTTOPLEFT)
        );
        assert_eq!(
            hit_test_resize_border(POINT { x: 798, y: 2 }, sz, 6),
            Some(HTTOPRIGHT)
        );
        assert_eq!(
            hit_test_resize_border(POINT { x: 2, y: 498 }, sz, 6),
            Some(HTBOTTOMLEFT)
        );
        assert_eq!(
            hit_test_resize_border(POINT { x: 798, y: 498 }, sz, 6),
            Some(HTBOTTOMRIGHT)
        );
        assert_eq!(
            hit_test_resize_border(POINT { x: 400, y: 3 }, sz, 6),
            Some(HTTOP)
        );
        assert_eq!(
            hit_test_resize_border(POINT { x: 400, y: 497 }, sz, 6),
            Some(HTBOTTOM)
        );
        assert_eq!(
            hit_test_resize_border(POINT { x: 3, y: 250 }, sz, 6),
            Some(HTLEFT)
        );
        assert_eq!(
            hit_test_resize_border(POINT { x: 797, y: 250 }, sz, 6),
            Some(HTRIGHT)
        );
        assert_eq!(
            hit_test_resize_border(POINT { x: 400, y: 250 }, sz, 6),
            None
        );
    }
}
