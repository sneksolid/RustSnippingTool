//! Single-instance lifetime and settings activation over a hidden native window.
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_APP,
};
use windows::core::{PCWSTR, w};

use crate::error::{AppError, Result};
use crate::platform::activation_log;

pub const CONTROL_MESSAGE: u32 = WM_APP + 62;
const REQUEST_SETTINGS: WPARAM = WPARAM(3);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ResidentAction {
    Settings,
}

/// Keeps one background process alive. A later launch asks the owner to open Settings.
pub struct InstanceLock(HANDLE);

impl InstanceLock {
    pub fn acquire() -> Result<Option<Self>> {
        activation_log::record(
            "mutex_create_attempt",
            "name=Local\\NativeSnippingTool.Instance",
        );
        // SAFETY: The named mutex handle is retained until the UI loop exits.
        let handle = match unsafe {
            CreateMutexW(None, false, w!("Local\\NativeSnippingTool.Instance"))
        } {
            Ok(handle) => handle,
            Err(error) => {
                activation_log::record("mutex_create_failed", &format!("code={}", error.code().0));
                return Err(AppError::win32("instance mutex", error));
            }
        };
        if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            activation_log::record("first_instance_created", "mutex=owned");
            return Ok(Some(Self(handle)));
        }
        activation_log::record("second_launch_detected", "mutex=already_exists");
        unsafe {
            let _ = CloseHandle(handle);
        }

        // The owner creates its hidden window immediately after acquiring the mutex.
        for attempt in 0..60 {
            if attempt == 0 {
                activation_log::record("ipc_connection_attempted", "endpoint=hidden_window");
            }
            if let Ok(hwnd) = unsafe { FindWindowW(w!("SnippingTool.MainWindow"), PCWSTR::null()) }
            {
                let mut resident_pid = 0;
                let resident_tid =
                    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut resident_pid)) };
                activation_log::record(
                    "ipc_connection_succeeded",
                    &format!(
                        "endpoint=hidden_window hwnd=0x{:X} resident_tid={resident_tid} resident_pid={resident_pid}",
                        hwnd.0 as usize
                    ),
                );
                match unsafe { AllowSetForegroundWindow(resident_pid) } {
                    Ok(()) => activation_log::record(
                        "foreground_permission_delegated",
                        &format!("resident_pid={resident_pid} result=true"),
                    ),
                    Err(error) => activation_log::record(
                        "foreground_permission_delegation_failed",
                        &format!(
                            "resident_pid={resident_pid} result=false error=0x{:08X}",
                            error.code().0 as u32
                        ),
                    ),
                }
                // SAFETY: The hidden top-level window is the owner's UI-thread IPC endpoint.
                match unsafe {
                    PostMessageW(Some(hwnd), CONTROL_MESSAGE, REQUEST_SETTINGS, LPARAM(0))
                } {
                    Ok(()) => {
                        activation_log::record(
                            "activation_request_sent",
                            "action=settings delivery=PostMessageW",
                        );
                        activation_log::record(
                            "second_instance_exit_after_send",
                            "delivery_acknowledged=false",
                        );
                        return Ok(None);
                    }
                    Err(error) => {
                        activation_log::record(
                            "activation_request_failed",
                            &format!("stage=PostMessageW code={}", error.code().0),
                        );
                        return Err(AppError::win32(
                            "request Settings in existing instance",
                            error,
                        ));
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        activation_log::record(
            "ipc_connection_failed",
            "endpoint=hidden_window timeout_ms=3000",
        );
        Err(AppError::message(
            "instance activation",
            "the existing instance did not create its IPC window",
        ))
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
