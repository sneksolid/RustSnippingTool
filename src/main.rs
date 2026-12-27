#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::{PCWSTR, w};

use snipping_tool::log::{self, Level};
use snipping_tool::{app, log_error, log_info, platform};

fn main() -> ExitCode {
    log::init_from_env(if cfg!(debug_assertions) {
        Level::Debug
    } else {
        Level::Info
    });

    let _com = match platform::com::ComGuard::new_sta() {
        Ok(guard) => guard,
        Err(err) => {
            log_error!("COM initialization failed: {err}");
            show_error(&err.to_string());
            return ExitCode::FAILURE;
        }
    };

    log_info!("starting snipping-tool v{}", env!("CARGO_PKG_VERSION"));

    match app::run() {
        Ok(code) => {
            log_info!("exiting with code {code}");
            if code == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            log_error!("application error: {err}");
            show_error(&err.to_string());
            ExitCode::FAILURE
        }
    }
}

fn show_error(detail: &str) {
    let message: Vec<u16> = detail.encode_utf16().chain(Some(0)).collect();
    // SAFETY: Both strings are NUL-terminated and remain valid for the modal dialog.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(message.as_ptr()),
            w!("Snipping Tool"),
            MB_OK | MB_ICONERROR,
        );
    }
}
