//! Small per-user log for single-instance activation diagnostics.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

static PROCESS_CONTEXT: OnceLock<String> = OnceLock::new();

fn process_context() -> &'static str {
    PROCESS_CONTEXT.get_or_init(|| {
        let mut session_id = 0;
        let session =
            if unsafe { ProcessIdToSessionId(std::process::id(), &mut session_id) }.is_ok() {
                session_id.to_string()
            } else {
                "unknown".into()
            };
        let elevated = unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                "unknown"
            } else {
                let mut info = TOKEN_ELEVATION::default();
                let mut returned_length = 0;
                let result = GetTokenInformation(
                    token,
                    TokenElevation,
                    Some((&mut info as *mut TOKEN_ELEVATION).cast()),
                    std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                    &mut returned_length,
                );
                let _ = CloseHandle(token);
                if result.is_err() {
                    "unknown"
                } else if info.TokenIsElevated != 0 {
                    "true"
                } else {
                    "false"
                }
            }
        };
        format!("session={session} elevated={elevated}")
    })
}

/// Appends a diagnostic line without recording usernames, paths, or screenshot data.
pub fn record(event: &str, detail: &str) {
    let Some(root) = std::env::var_os("LOCALAPPDATA") else {
        crate::log_warn!(
            "activation diagnostic log unavailable: LOCALAPPDATA is unset; event={event}"
        );
        return;
    };
    let directory = std::path::PathBuf::from(root).join("NativeSnippingTool");
    let result = (|| -> std::io::Result<()> {
        fs::create_dir_all(&directory)?;
        let path = directory.join("activation.log");
        if fs::metadata(&path).is_ok_and(|metadata| metadata.len() > 256 * 1024) {
            let _ = fs::remove_file(directory.join("activation.previous.log"));
            fs::rename(&path, directory.join("activation.previous.log"))?;
        }
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        let line = format!(
            "unix={seconds} pid={} {} event={event} {detail}\r\n",
            std::process::id(),
            process_context()
        );
        file.write_all(line.as_bytes())
    })();
    if let Err(error) = result {
        crate::log_warn!(
            "activation diagnostic log write failed: kind={:?}",
            error.kind()
        );
    }
}
