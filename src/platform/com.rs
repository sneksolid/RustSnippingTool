//! COM apartment initialization guard.

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::core::HRESULT;

use crate::error::{AppError, Result};

// RPC_E_CHANGED_MODE (0x80010106) indicates COM is already initialized on this thread with a
// different concurrency model; CoUninitialize must not be called in that case.
const S_FALSE: HRESULT = HRESULT(1);
const RPC_E_CHANGED_MODE: HRESULT = HRESULT(0x8001_0106_u32 as i32);

/// Calls `CoUninitialize` on drop when this guard owns the apartment initialization.
pub struct ComGuard {
    should_uninitialize: bool,
}

impl ComGuard {
    /// Initializes COM as a single-threaded apartment (required for shell/UI/clipboard APIs).
    pub fn new_sta() -> Result<Self> {
        // SAFETY: Called on the thread entering the UI message loop with null reserved pointer
        // and valid COINIT flags. Balanced by `CoUninitialize` in `Drop` on success.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };

        if hr.is_ok() || hr == S_FALSE {
            Ok(Self {
                should_uninitialize: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Err(AppError::win32(
                "CoInitializeEx (thread already initialized with incompatible mode)",
                windows::core::Error::from_hresult(hr),
            ))
        } else {
            Err(AppError::win32(
                "CoInitializeEx",
                windows::core::Error::from_hresult(hr),
            ))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninitialize {
            // SAFETY: Paired with a successful `CoInitializeEx` on this same thread.
            unsafe { CoUninitialize() };
        }
    }
}
