//! Win32 debugger output helper.

use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::core::PCWSTR;

/// Emits a line to the attached Windows debugger (`OutputDebugStringW`).
pub fn output_debug_line(line: &str) {
    let mut wide: Vec<u16> = line.encode_utf16().collect();
    wide.push(b'\n' as u16);
    wide.push(0);

    // SAFETY: `wide` is a valid, NUL-terminated UTF-16 buffer alive for the duration of the call.
    unsafe { OutputDebugStringW(PCWSTR::from_raw(wide.as_ptr())) };
}
