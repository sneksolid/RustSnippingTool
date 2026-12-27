//! DirectComposition device, HWND target, and root visual binding (UI thread only).

use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISwapChain1};

use crate::error::{AppError, Result};
use crate::platform::dpi::SizePx;
use crate::{log_debug, log_info};

/// Owns the DirectComposition device, HWND target, and root visual displaying a swap chain.
pub struct CompositionSurface {
    root_visual: Option<IDCompositionVisual>,
    target: Option<IDCompositionTarget>,
    device: Option<IDCompositionDevice>,
}

impl CompositionSurface {
    /// Initializes DirectComposition for `dxgi_device`, binds a target to `hwnd`, attaches
    /// `swap_chain` to the root visual, and commits the visual tree.
    pub fn create(
        dxgi_device: &IDXGIDevice,
        hwnd: HWND,
        swap_chain: &IDXGISwapChain1,
        surface: SizePx,
        logical: SizePx,
    ) -> Result<Self> {
        // SAFETY: `dxgi_device` is a live BGRA-capable DXGI device owned by the UI thread.
        let device: IDCompositionDevice = unsafe { DCompositionCreateDevice(dxgi_device) }
            .map_err(|e| AppError::win32("DCompositionCreateDevice", e))?;

        // SAFETY: `hwnd` is a live top-level window owned by the calling thread, created with
        // `WS_EX_NOREDIRECTIONBITMAP`.
        let target = unsafe { device.CreateTargetForHwnd(hwnd, true) }
            .map_err(|e| AppError::win32("IDCompositionDevice::CreateTargetForHwnd", e))?;

        // SAFETY: `device` is valid on the UI thread.
        let root_visual = unsafe { device.CreateVisual() }
            .map_err(|e| AppError::win32("IDCompositionDevice::CreateVisual", e))?;

        // SAFETY: Attaches the DXGI composition swap chain to the root visual.
        unsafe { root_visual.SetContent(swap_chain) }
            .map_err(|e| AppError::win32("IDCompositionVisual::SetContent", e))?;

        if surface != logical {
            let transform = Matrix3x2 {
                m11: logical.width as f32 / surface.width as f32,
                m22: logical.height as f32 / surface.height as f32,
                ..Matrix3x2::identity()
            };
            // SAFETY: The matrix maps the bounded preview to the physical desktop window.
            unsafe { root_visual.SetTransform2(&transform) }
                .map_err(|e| AppError::win32("IDCompositionVisual::SetTransform", e))?;
        }

        // SAFETY: Sets `root_visual` as the root of the HWND composition target.
        unsafe { target.SetRoot(&root_visual) }
            .map_err(|e| AppError::win32("IDCompositionTarget::SetRoot", e))?;

        // SAFETY: Commits the pending visual tree changes to DWM.
        unsafe { device.Commit() }
            .map_err(|e| AppError::win32("IDCompositionDevice::Commit", e))?;

        log_info!(
            "DirectComposition visual tree committed (hwnd=0x{:X}, topmost=true)",
            hwnd.0 as usize
        );

        Ok(Self {
            root_visual: Some(root_visual),
            target: Some(target),
            device: Some(device),
        })
    }

    /// Commits any pending DirectComposition visual tree updates.
    pub fn commit(&self) -> Result<()> {
        let device = self.device.as_ref().ok_or_else(|| {
            AppError::message(
                "CompositionSurface::commit",
                "DirectComposition device already shut down",
            )
        })?;

        // SAFETY: `device` is live on the owning UI thread.
        unsafe { device.Commit() }.map_err(|e| AppError::win32("IDCompositionDevice::Commit", e))
    }

    #[cfg(test)]
    pub(super) fn wait_for_commit(&self) -> Result<()> {
        let device = self.device.as_ref().ok_or_else(|| {
            AppError::message("DirectComposition commit", "device already shut down")
        })?;
        // SAFETY: The composition device is live on the owning test thread.
        unsafe { device.WaitForCommitCompletion() }
            .map_err(|e| AppError::win32("IDCompositionDevice::WaitForCommitCompletion", e))
    }

    /// Detaches swap-chain content and root visual, commits cleanup, and releases COM interfaces.
    pub fn shutdown(mut self) {
        self.release_resources();
    }

    fn release_resources(&mut self) {
        if let Some(visual) = self.root_visual.take() {
            // SAFETY: Best-effort detach of swap chain before releasing visual.
            unsafe {
                let _ = visual.SetContent(None);
            }
            drop(visual);
            log_debug!("DirectComposition root visual detached and released");
        }
        if let Some(target) = self.target.take() {
            // SAFETY: Best-effort detach of root visual from HWND target.
            unsafe {
                let _ = target.SetRoot(None);
            }
            drop(target);
            log_debug!("DirectComposition HWND target detached and released");
        }
        if let Some(device) = self.device.take() {
            // SAFETY: Flush pending detachments to DWM before dropping device.
            unsafe {
                let _ = device.Commit();
            }
            drop(device);
            log_debug!("DirectComposition device released");
        }
    }
}

impl Drop for CompositionSurface {
    fn drop(&mut self) {
        self.release_resources();
    }
}
