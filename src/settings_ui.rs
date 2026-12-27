//! Native settings dialog and per-user sign-in registration.
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{
    COLORREF, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND, LPARAM, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, HBRUSH, HDC, SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows::Win32::UI::Controls::{
    BST_CHECKED, BST_UNCHECKED, CheckDlgButton, CheckRadioButton, IsDlgButtonChecked,
    SetWindowTheme,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, IsWindowEnabled, SetFocus, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    DialogBoxParamW, EndDialog, FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx,
    GW_HWNDPREV, GW_OWNER, GWL_EXSTYLE, GetDlgCtrlID, GetDlgItem, GetDlgItemTextW,
    GetForegroundWindow, GetParent, GetSystemMetrics, GetWindow, GetWindowRect,
    GetWindowThreadProcessId, IDCANCEL, IDOK, IsIconic, IsWindow, IsWindowVisible, MB_ICONERROR,
    MB_OK, MessageBoxW, PostMessageW, SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETWORKAREA, SW_RESTORE,
    SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetDlgItemTextW, SetForegroundWindow, SetWindowPos,
    ShowWindow, SystemParametersInfoW, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLORBTN,
    WM_CTLCOLORDLG, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_INITDIALOG, WM_KEYDOWN, WM_NCDESTROY,
    WM_SHOWWINDOW, WM_SYSKEYDOWN, WS_EX_APPWINDOW,
};
use windows::core::{PCWSTR, w};

use crate::error::{AppError, Result};
use crate::gfx::theme::Theme;
use crate::platform::shortcuts;
use crate::settings::{DEFAULT_HOTKEYS, HotkeyBinding, SavePolicy, Settings, choose_folder};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("NativeSnippingTool");
static BODY_BRUSH: AtomicIsize = AtomicIsize::new(0);
static EDIT_BRUSH: AtomicIsize = AtomicIsize::new(0);
static ACTIVE_DIALOG: AtomicIsize = AtomicIsize::new(0);
const SETTINGS_VISIBILITY_PROBE: u32 = WM_APP + 64;

fn hwnd_number(hwnd: HWND) -> usize {
    hwnd.0 as usize
}

fn record_dialog_snapshot(stage: &str, hwnd: HWND) {
    let owner = unsafe { GetWindow(hwnd, GW_OWNER) }.unwrap_or_default();
    let parent = unsafe { GetParent(hwnd) }.unwrap_or_default();
    let mut dialog_pid = 0;
    let dialog_thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut dialog_pid)) };
    let mut owner_pid = 0;
    let owner_thread = if owner.0.is_null() {
        0
    } else {
        unsafe { GetWindowThreadProcessId(owner, Some(&mut owner_pid)) }
    };
    let mut rect = RECT::default();
    let rect_valid = unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok();
    let foreground = unsafe { GetForegroundWindow() };
    let z_above = unsafe { GetWindow(hwnd, GW_HWNDPREV) }.unwrap_or_default();
    let mut cloaked = u32::MAX;
    let cloak_query_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok();
    let virtual_x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let virtual_y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let virtual_w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let virtual_h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    let primary_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let primary_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    crate::platform::activation_log::record(
        stage,
        &format!(
            "hwnd=0x{:X} owner=0x{:X} parent=0x{:X} dialog_tid={dialog_thread} dialog_pid={dialog_pid} owner_tid={owner_thread} owner_pid={owner_pid} current_tid={} current_pid={} is_window={} visible={} enabled={} iconic={} cloaked={} cloak_query_ok={} rect_valid={} rect=({},{}-{},{} ) foreground=0x{:X} foreground_is_dialog={} z_above=0x{:X} virtual=({},{} {}x{}) primary={}x{}",
            hwnd_number(hwnd),
            hwnd_number(owner),
            hwnd_number(parent),
            unsafe { GetCurrentThreadId() },
            unsafe { GetCurrentProcessId() },
            unsafe { IsWindow(Some(hwnd)).as_bool() },
            unsafe { IsWindowVisible(hwnd).as_bool() },
            unsafe { IsWindowEnabled(hwnd).as_bool() },
            unsafe { IsIconic(hwnd).as_bool() },
            cloaked,
            cloak_query_ok,
            rect_valid,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            hwnd_number(foreground),
            foreground == hwnd,
            hwnd_number(z_above),
            virtual_x,
            virtual_y,
            virtual_w,
            virtual_h,
            primary_w,
            primary_h,
        ),
    );
}

fn center_on_primary_work_area(hwnd: HWND) -> windows::core::Result<()> {
    let mut window = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut window)? };
    let mut work = RECT::default();
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )?;
    }
    let width = window.right - window.left;
    let height = window.bottom - window.top;
    let x = work.left + ((work.right - work.left - width) / 2).max(0);
    let y = work.top + ((work.bottom - work.top - height) / 2).max(0);
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            x,
            y,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )?;
    }
    crate::platform::activation_log::record(
        "settings_centered_primary_work_area",
        &format!("x={x} y={y} width={width} height={height}"),
    );
    Ok(())
}

fn activate_dialog(hwnd: HWND, source: &str) -> bool {
    if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        crate::platform::activation_log::record(
            "settings_activation_failed",
            &format!("source={source} reason=invalid_hwnd"),
        );
        return false;
    }

    let was_minimized = unsafe { IsIconic(hwnd).as_bool() };
    if was_minimized {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    } else if !unsafe { IsWindowVisible(hwnd).as_bool() } {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        }
    }

    let foreground_before = unsafe { GetForegroundWindow() };
    let foreground_call_made = foreground_before != hwnd;
    let foreground_call_result = if foreground_call_made {
        unsafe { SetForegroundWindow(hwnd).as_bool() }
    } else {
        true
    };
    let foreground_after = unsafe { GetForegroundWindow() };
    let foreground_is_dialog = foreground_after == hwnd;
    let flash_requested = !foreground_is_dialog;
    if flash_requested {
        let info = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd,
            dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
            uCount: 0,
            dwTimeout: 0,
        };
        let _ = unsafe { FlashWindowEx(&info) };
    }
    crate::platform::activation_log::record(
        "settings_activation_attempt",
        &format!(
            "source={source} was_minimized={was_minimized} visible={} foreground_call_made={foreground_call_made} set_foreground_result={foreground_call_result} foreground_before=0x{:X} foreground_after=0x{:X} foreground_is_dialog={foreground_is_dialog} notification_flash={flash_requested}",
            unsafe { IsWindowVisible(hwnd).as_bool() },
            hwnd_number(foreground_before),
            hwnd_number(foreground_after),
        ),
    );
    foreground_is_dialog
}

/// Activates the current modal Settings HWND without creating another dialog.
pub fn activate_existing() -> bool {
    let hwnd = HWND(ACTIVE_DIALOG.load(Ordering::Acquire) as *mut _);
    if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        if !hwnd.0.is_null() {
            let _ = ACTIVE_DIALOG.compare_exchange(
                hwnd.0 as isize,
                0,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
        return false;
    }
    let _ = activate_dialog(hwnd, "existing_settings_dialog");
    true
}

fn gdi_color(color: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F) -> COLORREF {
    let r = (color.r * 255.0).round() as u32;
    let g = (color.g * 255.0).round() as u32;
    let b = (color.b * 255.0).round() as u32;
    COLORREF(r | (g << 8) | (b << 16))
}

fn disable_visual_theme_for_text_controls(hwnd: HWND) {
    // These controls sit directly on the custom dark surface. Their themed Windows renderer
    // ignores WM_CTLCOLORBTN text colors and draws light-theme black labels.
    for id in [
        1100, 1101, 1102, 1103, 1104, 1105, 1106, 1005, 1020, 1021, 1022, 1023,
    ] {
        let Ok(control) = (unsafe { GetDlgItem(Some(hwnd), id) }) else {
            continue;
        };
        // Empty theme names select the classic GDI renderer, which honors our foreground and
        // background colors. Keep push buttons themed on their light native button surfaces.
        if let Err(error) = unsafe { SetWindowTheme(control, w!(""), w!("")) } {
            crate::log_warn!("could not apply dark text colors to Settings control {id}: {error}");
        }
    }
}

fn shared_brush(slot: &AtomicIsize, color: COLORREF) -> HBRUSH {
    let existing = slot.load(Ordering::Relaxed);
    if existing != 0 {
        return HBRUSH(existing as *mut _);
    }
    let created = unsafe { CreateSolidBrush(color) };
    let raw = created.0 as isize;
    match slot.compare_exchange(0, raw, Ordering::Relaxed, Ordering::Relaxed) {
        Ok(_) => created,
        Err(winner) => {
            unsafe {
                let _ = DeleteObject(created.into());
            }
            HBRUSH(winner as *mut _)
        }
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn startup_command() -> Result<Vec<u16>> {
    let path = std::env::current_exe()
        .map_err(|e| AppError::message("startup executable", e.to_string()))?;
    let mut command = vec![b'"' as u16];
    command.extend(path.as_os_str().encode_wide());
    command.push(b'"' as u16);
    command.push(0);
    Ok(command)
}

fn startup_enabled() -> bool {
    let mut buffer = vec![0u16; 32768];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: The buffer is writable and its byte size is supplied to the registry API.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    result == ERROR_SUCCESS
        && startup_command().is_ok_and(|command| {
            let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
            command[..command.len() - 1] == buffer[..end]
        })
}

fn set_startup(enabled: bool) -> Result<()> {
    let mut key = HKEY::default();
    // SAFETY: The key and value are confined to this application's per-user Run entry.
    let result = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if result != ERROR_SUCCESS {
        return Err(AppError::message(
            "startup registration",
            format!("Windows error {}", result.0),
        ));
    }
    let result = if enabled {
        let command = startup_command();
        match command {
            Ok(command) => {
                // SAFETY: UTF-16 storage remains valid for the registry call.
                let bytes = unsafe {
                    std::slice::from_raw_parts(command.as_ptr().cast::<u8>(), command.len() * 2)
                };
                unsafe { RegSetValueExW(key, RUN_VALUE, None, REG_SZ, Some(bytes)) }
            }
            Err(e) => {
                unsafe {
                    let _ = RegCloseKey(key);
                }
                return Err(e);
            }
        }
    } else {
        unsafe { RegDeleteValueW(key, RUN_VALUE) }
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    if result != ERROR_SUCCESS && !(!enabled && result == ERROR_FILE_NOT_FOUND) {
        return Err(AppError::message(
            "startup registration",
            format!("Windows error {}", result.0),
        ));
    }
    Ok(())
}

struct DialogState<'a> {
    settings: &'a mut Settings,
    shortcut_status: &'a str,
    startup_initial: bool,
    hotkeys: [HotkeyBinding; 4],
    save_policy: SavePolicy,
    automatic_clipboard: bool,
    recording: Option<usize>,
}

fn message(hwnd: HWND, text: &str) {
    let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    // SAFETY: Both strings live through the modal message box.
    unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(text.as_ptr()),
            w!("Snipping Tool settings"),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn set_text(hwnd: HWND, id: i32, path: &Path) {
    let value = wide(path);
    unsafe {
        let _ = SetDlgItemTextW(hwnd, id, PCWSTR(value.as_ptr()));
    }
}

fn set_label(hwnd: HWND, id: i32, text: &str) {
    let value: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let _ = SetDlgItemTextW(hwnd, id, PCWSTR(value.as_ptr()));
    }
}

unsafe extern "system" fn recorder_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    subclass_id: usize,
    ref_data: usize,
) -> windows::Win32::Foundation::LRESULT {
    let state = ref_data as *mut DialogState<'static>;
    if !state.is_null() && matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN) {
        // SAFETY: The subclass is installed only while its modal DialogState is alive.
        let state = unsafe { &mut *state };
        if let Some(index) = state.recording {
            let key = wp.0 as u16;
            if matches!(key, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5) {
                return windows::Win32::Foundation::LRESULT(0);
            }
            if key == VK_ESCAPE.0 {
                state.recording = None;
                let label = shortcuts::format_binding(state.hotkeys[index]);
                if let Ok(parent) = unsafe { GetParent(hwnd) } {
                    set_label(parent, 1010 + index as i32, &label);
                }
                return windows::Win32::Foundation::LRESULT(0);
            }
            let mut modifiers = 0;
            if unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0 {
                modifiers |= 1;
            }
            if unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0 {
                modifiers |= 2;
            }
            if unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0 {
                modifiers |= 4;
            }
            state.hotkeys[index] = HotkeyBinding { modifiers, key };
            state.recording = None;
            let label = shortcuts::format_binding(state.hotkeys[index]);
            if let Ok(parent) = unsafe { GetParent(hwnd) } {
                set_label(parent, 1010 + index as i32, &label);
            }
            return windows::Win32::Foundation::LRESULT(0);
        }
    }
    if msg == WM_NCDESTROY {
        // SAFETY: Removes this callback from the child control before its state is released.
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(recorder_proc), subclass_id);
        }
    }
    // SAFETY: Forwarding unhandled messages to the original button procedure.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

fn folder_text(hwnd: HWND) -> PathBuf {
    let mut buffer = vec![0u16; 32768];
    let len = unsafe { GetDlgItemTextW(hwnd, 1001, &mut buffer) } as usize;
    use std::os::windows::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]))
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWLP_USERDATA, GetWindowLongPtrW, SetWindowLongPtrW,
    };
    if msg == WM_INITDIALOG {
        record_dialog_snapshot("settings_hwnd_created", hwnd);
        ACTIVE_DIALOG.store(hwnd.0 as isize, Ordering::Release);
        let extended_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                extended_style | WS_EX_APPWINDOW.0 as isize,
            );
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
        crate::platform::activation_log::record(
            "settings_taskbar_style_applied",
            &format!(
                "appwindow={}",
                unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } & WS_EX_APPWINDOW.0 as isize != 0
            ),
        );
        if let Err(error) = center_on_primary_work_area(hwnd) {
            crate::platform::activation_log::record(
                "settings_centering_failed",
                &format!("error=0x{:08X}", error.code().0 as u32),
            );
        }
        // SAFETY: The caller keeps DialogState alive until DialogBoxParamW returns.
        let state = unsafe { &mut *(lp.0 as *mut DialogState<'_>) };
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp.0);
            disable_visual_theme_for_text_controls(hwnd);
            set_text(hwnd, 1001, &state.settings.destination);
            let status: Vec<u16> = state
                .shortcut_status
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let _ = SetDlgItemTextW(hwnd, 1004, PCWSTR(status.as_ptr()));
            set_label(
                hwnd,
                1031,
                &format!(
                    "Snipping Tool {} · x64 · Windows 10 22H2+",
                    env!("CARGO_PKG_VERSION")
                ),
            );
            for (index, binding) in state.hotkeys.iter().copied().enumerate() {
                set_label(
                    hwnd,
                    1010 + index as i32,
                    &shortcuts::format_binding(binding),
                );
                if let Ok(control) = GetDlgItem(Some(hwnd), 1010 + index as i32)
                    && !SetWindowSubclass(control, Some(recorder_proc), 1010 + index, lp.0 as usize)
                        .as_bool()
                {
                    message(hwnd, "The shortcut recorder could not be initialized.");
                }
            }
            let _ = CheckDlgButton(
                hwnd,
                1005,
                if state.startup_initial {
                    BST_CHECKED
                } else {
                    BST_UNCHECKED
                },
            );
            let selected = match state.save_policy {
                SavePolicy::Automatic => 1020,
                SavePolicy::Ask => 1021,
                SavePolicy::Never => 1022,
            };
            let _ = CheckRadioButton(hwnd, 1020, 1022, selected);
            let _ = CheckDlgButton(
                hwnd,
                1023,
                if state.automatic_clipboard {
                    BST_CHECKED
                } else {
                    BST_UNCHECKED
                },
            );
        }
        record_dialog_snapshot("settings_initialization_completed", hwnd);
        return 1;
    }
    if msg == WM_SHOWWINDOW && wp.0 != 0 {
        record_dialog_snapshot("settings_show_notification", hwnd);
        if let Err(error) =
            unsafe { PostMessageW(Some(hwnd), SETTINGS_VISIBILITY_PROBE, WPARAM(0), LPARAM(0)) }
        {
            crate::platform::activation_log::record(
                "settings_visibility_probe_post_failed",
                &format!("code={}", error.code().0),
            );
        }
        return 0;
    }
    if msg == SETTINGS_VISIBILITY_PROBE {
        record_dialog_snapshot("settings_post_show_snapshot", hwnd);
        let _ = activate_dialog(hwnd, "settings_initial_display");
        return 0;
    }
    if msg == WM_ACTIVATE {
        record_dialog_snapshot(
            if wp.0 == 0 {
                "settings_deactivated"
            } else {
                "settings_activated"
            },
            hwnd,
        );
    }
    if msg == WM_NCDESTROY {
        record_dialog_snapshot("settings_window_destroyed", hwnd);
        let _ =
            ACTIVE_DIALOG.compare_exchange(hwnd.0 as isize, 0, Ordering::AcqRel, Ordering::Acquire);
    }
    if matches!(
        msg,
        WM_CTLCOLORDLG | WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORBTN
    ) {
        let hdc = HDC(wp.0 as *mut _);
        let dark = COLORREF(0x0027_211c);
        let edit = COLORREF(0x0030_2924);
        let (brush, background) = if msg == WM_CTLCOLOREDIT {
            (shared_brush(&EDIT_BRUSH, edit), edit)
        } else {
            (shared_brush(&BODY_BRUSH, dark), dark)
        };
        unsafe {
            let child = HWND(lp.0 as *mut _);
            let palette = Theme::dark();
            let text_color = if !IsWindowEnabled(child).as_bool() {
                gdi_color(palette.text_inactive)
            } else if msg == WM_CTLCOLORSTATIC && matches!(GetDlgCtrlID(child), 1004 | 1031) {
                gdi_color(palette.text_secondary)
            } else {
                gdi_color(palette.text_primary)
            };
            let _ = SetTextColor(hdc, text_color);
            let _ = SetBkColor(hdc, background);
            let _ = SetBkMode(hdc, TRANSPARENT);
        }
        return brush.0 as isize;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut DialogState<'_>;
    if ptr.is_null() {
        return 0;
    }
    // SAFETY: DialogBoxParamW owns this synchronous call and the pointer is live.
    let state = unsafe { &mut *ptr };
    if msg == WM_CLOSE {
        unsafe {
            let _ = EndDialog(hwnd, 0);
        }
        return 1;
    }
    if msg != WM_COMMAND {
        return 0;
    }
    match (wp.0 & 0xffff) as i32 {
        id @ 1010..=1013 => {
            let index = (id - 1010) as usize;
            state.recording = Some(index);
            set_label(hwnd, id, "Press shortcut... (Esc cancels)");
            unsafe {
                if let Ok(control) = GetDlgItem(Some(hwnd), id) {
                    let _ = SetFocus(Some(control));
                }
            }
        }
        1014 => {
            state.hotkeys = DEFAULT_HOTKEYS;
            for (index, binding) in state.hotkeys.iter().copied().enumerate() {
                set_label(
                    hwnd,
                    1010 + index as i32,
                    &shortcuts::format_binding(binding),
                );
            }
        }
        1002 => match choose_folder(hwnd, &folder_text(hwnd)) {
            Ok(Some(path)) => set_text(hwnd, 1001, &path),
            Ok(None) => {}
            Err(e) => message(hwnd, &e.to_string()),
        },
        1003 => set_text(hwnd, 1001, &state.settings.default_destination),
        id if id == IDOK.0 => {
            let path = folder_text(hwnd);
            // The default folder may not exist until the first save.
            let validation = if path == state.settings.default_destination {
                std::fs::create_dir_all(&path)
                    .map_err(|e| AppError::message("create destination", e.to_string()))
            } else {
                Ok(())
            };
            let save_policy = match (1020..=1022)
                .find(|&id| unsafe { IsDlgButtonChecked(hwnd, id) } == BST_CHECKED.0)
            {
                Some(1020) => SavePolicy::Automatic,
                Some(1021) => SavePolicy::Ask,
                Some(1022) => SavePolicy::Never,
                _ => state.save_policy,
            };
            let automatic_clipboard = unsafe { IsDlgButtonChecked(hwnd, 1023) } == BST_CHECKED.0;
            let result = validation
                .and_then(|()| state.settings.set_destination(&path))
                .and_then(|()| state.settings.set_hotkeys(state.hotkeys))
                .and_then(|()| {
                    state
                        .settings
                        .set_workflow(save_policy, automatic_clipboard)
                })
                .and_then(|()| {
                    let enabled = unsafe { IsDlgButtonChecked(hwnd, 1005) } == BST_CHECKED.0;
                    if enabled != state.startup_initial {
                        set_startup(enabled)?;
                        state.startup_initial = enabled;
                    }
                    Ok(())
                });
            match result {
                Ok(()) => unsafe {
                    let _ = EndDialog(hwnd, 1);
                },
                Err(e) => message(hwnd, &e.to_string()),
            }
        }
        id if id == IDCANCEL.0 => unsafe {
            let _ = EndDialog(hwnd, 0);
        },
        _ => return 0,
    }
    1
}

pub fn show(hwnd: HWND, settings: &mut Settings, shortcut_status: &str) -> Result<bool> {
    if activate_existing() {
        return Ok(false);
    }
    let mut owner_pid = 0;
    let owner_thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner_pid)) };
    crate::platform::activation_log::record(
        "settings_dialog_starting",
        &format!(
            "owner=0x{:X} owner_valid={} owner_visible={} owner_enabled={} owner_tid={owner_thread} owner_pid={owner_pid} current_tid={} current_pid={}",
            hwnd_number(hwnd),
            unsafe { IsWindow(Some(hwnd)).as_bool() },
            unsafe { IsWindowVisible(hwnd).as_bool() },
            unsafe { IsWindowEnabled(hwnd).as_bool() },
            unsafe { GetCurrentThreadId() },
            unsafe { GetCurrentProcessId() },
        ),
    );
    let module =
        unsafe { GetModuleHandleW(None) }.map_err(|e| AppError::win32("settings module", e))?;
    let mut state = DialogState {
        hotkeys: settings.hotkeys,
        save_policy: settings.save_policy,
        automatic_clipboard: settings.automatic_clipboard,
        settings,
        shortcut_status,
        startup_initial: startup_enabled(),
        recording: None,
    };
    // SAFETY: Resource 101 is a dialog template in this module. State lives through the modal call.
    let result = unsafe {
        DialogBoxParamW(
            Some(module.into()),
            PCWSTR(101usize as *const u16),
            Some(hwnd),
            Some(dialog_proc),
            LPARAM((&mut state as *mut DialogState<'_>) as isize),
        )
    };
    if result == -1 {
        let error = AppError::last_win32("settings dialog");
        let code = error.hresult().map(|value| value.0).unwrap_or_default();
        crate::platform::activation_log::record(
            "settings_dialog_failed",
            &format!("stage=DialogBoxParamW code={code}"),
        );
        return Err(error);
    }
    crate::platform::activation_log::record(
        "settings_dialog_returned",
        &format!(
            "result={result} owner_valid={} owner_enabled={}",
            unsafe { IsWindow(Some(hwnd)).as_bool() },
            unsafe { IsWindowEnabled(hwnd).as_bool() }
        ),
    );
    Ok(result == 1)
}
