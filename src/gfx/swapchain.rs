//! DXGI composition swap chain (BGRA8 premultiplied alpha).
//!
//! DirectComposition visual binding is intentionally deferred to Milestone 2B-2.

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIFactory2,
    IDXGISurface, IDXGISwapChain1,
};

use crate::error::{AppError, Result};
use crate::gfx::d2d::{RenderContext, is_recreate_target_error};
use crate::gfx::device::is_device_lost_hresult;
use crate::gfx::theme::Theme;
use crate::platform::dpi::SizePx;
use crate::ui::WindowChrome;
use crate::{log_debug, log_info};

const SWAP_CHAIN_BUFFER_COUNT: u32 = 2;

/// Outcome of a swap-chain resize or present operation distinguishing recoverable device loss.
pub enum SurfaceStatus {
    Ok,
    Skipped,
    NeedsRecreate(AppError),
}

/// UI-thread-owned composition swap chain and its Direct2D back-buffer target bitmap.
pub struct CompositionSwapChain {
    target_bitmap: Option<ID2D1Bitmap1>,
    swap_chain: Option<IDXGISwapChain1>,
    size_px: SizePx,
    dpi: u32,
}

impl CompositionSwapChain {
    pub fn draw_editor_and_present(
        &self,
        ctx: &RenderContext,
        theme: &Theme,
        chrome: &WindowChrome,
        editor: &crate::editor::Editor,
        bitmap: &crate::gfx::GpuBitmap,
    ) -> Result<SurfaceStatus> {
        let target = self
            .target_bitmap
            .as_ref()
            .ok_or_else(|| AppError::message("editor present", "missing target"))?;
        let chain = self
            .swap_chain
            .as_ref()
            .ok_or_else(|| AppError::message("editor present", "missing swap chain"))?;
        if let Err(err) = ctx.draw_editor_target(
            target,
            (self.size_px, self.dpi),
            theme,
            chrome,
            editor,
            bitmap,
        ) {
            if is_recreate_target_error(&err) || err.hresult().is_some_and(is_device_lost_hresult) {
                return Ok(SurfaceStatus::NeedsRecreate(err));
            }
            return Err(err);
        }
        let hr = unsafe { chain.Present(0, DXGI_PRESENT(0)) };
        if hr.is_err() {
            let err = AppError::win32("Present(editor)", windows::core::Error::from_hresult(hr));
            return if is_device_lost_hresult(hr) {
                Ok(SurfaceStatus::NeedsRecreate(err))
            } else {
                Err(err)
            };
        }
        Ok(SurfaceStatus::Ok)
    }

    /// Creates a BGRA8 premultiplied composition swap chain sized to `size_px` (minimum 1x1).
    pub fn create(
        dxgi_factory: &IDXGIFactory2,
        dxgi_device: &IDXGIDevice,
        render_ctx: &RenderContext,
        size_px: SizePx,
        dpi: u32,
    ) -> Result<Self> {
        let clamped_size = clamp_surface_size(size_px);
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: clamped_size.width,
            Height: clamped_size.height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: SWAP_CHAIN_BUFFER_COUNT,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };

        // SAFETY: `dxgi_factory` and `dxgi_device` come from the same live D3D11 device; `desc`
        // satisfies Windows 10 composition swap-chain rules (BGRA8, premultiplied, flip sequential,
        // 2 buffers, stretch scaling).
        let swap_chain =
            unsafe { dxgi_factory.CreateSwapChainForComposition(dxgi_device, &desc, None) }
                .map_err(|e| AppError::win32("IDXGIFactory2::CreateSwapChainForComposition", e))?;

        let target_bitmap = create_target_bitmap(&swap_chain, render_ctx, dpi)?;

        log_info!(
            "DXGI composition swap chain created: {}x{} px dpi={} format=BGRA8 alpha=premultiplied buffers={} effect=flip_sequential",
            clamped_size.width,
            clamped_size.height,
            dpi,
            SWAP_CHAIN_BUFFER_COUNT
        );

        Ok(Self {
            target_bitmap: Some(target_bitmap),
            swap_chain: Some(swap_chain),
            size_px: clamped_size,
            dpi,
        })
    }

    pub fn swap_chain(&self) -> Option<&IDXGISwapChain1> {
        self.swap_chain.as_ref()
    }

    pub fn size_px(&self) -> SizePx {
        self.size_px
    }

    pub fn dpi(&self) -> u32 {
        self.dpi
    }

    /// Resizes swap-chain buffers and recreates the Direct2D back-buffer bitmap.
    ///
    /// Returns `SurfaceStatus::Skipped` for zero-sized surfaces (e.g. minimized windows).
    pub fn resize(
        &mut self,
        render_ctx: &RenderContext,
        new_size_px: SizePx,
        dpi: u32,
    ) -> Result<SurfaceStatus> {
        if new_size_px.width == 0 || new_size_px.height == 0 {
            log_debug!("skipping composition swap-chain resize for zero-sized surface");
            return Ok(SurfaceStatus::Skipped);
        }

        if new_size_px == self.size_px && dpi == self.dpi && self.target_bitmap.is_some() {
            return Ok(SurfaceStatus::Skipped);
        }

        let Some(swap_chain) = self.swap_chain.as_ref() else {
            return Err(AppError::message(
                "CompositionSwapChain::resize",
                "swap chain already shut down",
            ));
        };

        // Always detach D2D target and drop all back-buffer references before ResizeBuffers.
        render_ctx.set_target(None);
        drop(self.target_bitmap.take());

        let size_changed = new_size_px != self.size_px;
        if size_changed {
            // SAFETY: No outstanding references to swap-chain buffers remain after detaching and
            // dropping `target_bitmap`.
            let resize_res = unsafe {
                swap_chain.ResizeBuffers(
                    SWAP_CHAIN_BUFFER_COUNT,
                    new_size_px.width,
                    new_size_px.height,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )
            };

            if let Err(e) = resize_res {
                let err = AppError::win32("IDXGISwapChain1::ResizeBuffers", e);
                if err.hresult().is_some_and(is_device_lost_hresult) {
                    return Ok(SurfaceStatus::NeedsRecreate(err));
                }
                return Err(err);
            }
        }

        let target_bitmap = match create_target_bitmap(swap_chain, render_ctx, dpi) {
            Ok(bmp) => bmp,
            Err(err)
                if is_recreate_target_error(&err)
                    || err.hresult().is_some_and(is_device_lost_hresult) =>
            {
                return Ok(SurfaceStatus::NeedsRecreate(err));
            }
            Err(err) => return Err(err),
        };

        self.target_bitmap = Some(target_bitmap);
        self.size_px = new_size_px;
        self.dpi = dpi;
        render_ctx.set_dpi(dpi);

        log_debug!(
            "DXGI composition swap chain resized: {}x{} px dpi={} buffers_recreated={}",
            self.size_px.width,
            self.size_px.height,
            self.dpi,
            size_changed
        );

        Ok(SurfaceStatus::Ok)
    }

    /// Clears the back buffer with Direct2D and presents without blocking on VSync.
    ///
    /// Note: sync interval 0 avoids stalling while DirectComposition binding is deferred to 2B-2.
    pub fn clear_and_present(
        &self,
        render_ctx: &RenderContext,
        color: D2D1_COLOR_F,
    ) -> Result<SurfaceStatus> {
        let Some(target) = self.target_bitmap.as_ref() else {
            return Err(AppError::message(
                "CompositionSwapChain::clear_and_present",
                "target bitmap missing",
            ));
        };
        let Some(swap_chain) = self.swap_chain.as_ref() else {
            return Err(AppError::message(
                "CompositionSwapChain::clear_and_present",
                "swap chain already shut down",
            ));
        };

        if let Err(err) = render_ctx.clear_target(target, self.dpi, color) {
            if is_recreate_target_error(&err) || err.hresult().is_some_and(is_device_lost_hresult) {
                return Ok(SurfaceStatus::NeedsRecreate(err));
            }
            return Err(err);
        }

        // SAFETY: `swap_chain` is valid on the UI thread; sync interval 0 presents immediately.
        let hr = unsafe { swap_chain.Present(0, DXGI_PRESENT(0)) };
        if hr.is_err() {
            let err = AppError::win32(
                "IDXGISwapChain1::Present",
                windows::core::Error::from_hresult(hr),
            );
            if is_device_lost_hresult(hr) {
                return Ok(SurfaceStatus::NeedsRecreate(err));
            }
            return Err(err);
        }

        Ok(SurfaceStatus::Ok)
    }

    /// Draws centered DirectWrite status text into the back buffer with Direct2D and presents.
    pub fn draw_status_and_present(
        &self,
        render_ctx: &RenderContext,
        bg_color: D2D1_COLOR_F,
        text_color: D2D1_COLOR_F,
        text: &str,
    ) -> Result<SurfaceStatus> {
        let Some(target) = self.target_bitmap.as_ref() else {
            return Err(AppError::message(
                "CompositionSwapChain::draw_status_and_present",
                "target bitmap missing",
            ));
        };
        let Some(swap_chain) = self.swap_chain.as_ref() else {
            return Err(AppError::message(
                "CompositionSwapChain::draw_status_and_present",
                "swap chain already shut down",
            ));
        };

        if let Err(err) = render_ctx.draw_status_target(
            target,
            self.size_px,
            self.dpi,
            bg_color,
            text_color,
            text,
        ) {
            if is_recreate_target_error(&err) || err.hresult().is_some_and(is_device_lost_hresult) {
                return Ok(SurfaceStatus::NeedsRecreate(err));
            }
            return Err(err);
        }

        // SAFETY: `swap_chain` is valid on the UI thread; sync interval 0 presents immediately.
        let hr = unsafe { swap_chain.Present(0, DXGI_PRESENT(0)) };
        if hr.is_err() {
            let err = AppError::win32(
                "IDXGISwapChain1::Present",
                windows::core::Error::from_hresult(hr),
            );
            if is_device_lost_hresult(hr) {
                return Ok(SurfaceStatus::NeedsRecreate(err));
            }
            return Err(err);
        }

        Ok(SurfaceStatus::Ok)
    }

    /// Draws the dark-themed custom title bar shell and presents immediately.
    pub fn draw_shell_and_present(
        &self,
        render_ctx: &RenderContext,
        theme: &Theme,
        chrome: &WindowChrome,
        body_text: &str,
    ) -> Result<SurfaceStatus> {
        let Some(target) = self.target_bitmap.as_ref() else {
            return Err(AppError::message(
                "CompositionSwapChain::draw_shell_and_present",
                "target bitmap missing",
            ));
        };
        let Some(swap_chain) = self.swap_chain.as_ref() else {
            return Err(AppError::message(
                "CompositionSwapChain::draw_shell_and_present",
                "swap chain already shut down",
            ));
        };

        if let Err(err) =
            render_ctx.draw_shell_target(target, self.size_px, self.dpi, theme, chrome, body_text)
        {
            if is_recreate_target_error(&err) || err.hresult().is_some_and(is_device_lost_hresult) {
                return Ok(SurfaceStatus::NeedsRecreate(err));
            }
            return Err(err);
        }

        // SAFETY: `swap_chain` is valid on the UI thread; sync interval 0 presents immediately.
        let hr = unsafe { swap_chain.Present(0, DXGI_PRESENT(0)) };
        if hr.is_err() {
            let err = AppError::win32(
                "IDXGISwapChain1::Present",
                windows::core::Error::from_hresult(hr),
            );
            if is_device_lost_hresult(hr) {
                return Ok(SurfaceStatus::NeedsRecreate(err));
            }
            return Err(err);
        }

        Ok(SurfaceStatus::Ok)
    }

    /// Draws the frozen-frame selection overlay and presents immediately.
    pub fn draw_overlay_and_present(
        &self,
        render_ctx: &RenderContext,
        snapshot: &crate::gfx::GpuBitmap,
        logical_size: SizePx,
        params: &crate::gfx::d2d::OverlayDrawParams<'_>,
    ) -> Result<SurfaceStatus> {
        let Some(target) = self.target_bitmap.as_ref() else {
            return Err(AppError::message(
                "CompositionSwapChain::draw_overlay_and_present",
                "target bitmap missing",
            ));
        };
        let Some(swap_chain) = self.swap_chain.as_ref() else {
            return Err(AppError::message(
                "CompositionSwapChain::draw_overlay_and_present",
                "swap chain already shut down",
            ));
        };

        if let Err(err) =
            render_ctx.draw_overlay_target(target, snapshot, logical_size, self.size_px, params)
        {
            if is_recreate_target_error(&err) || err.hresult().is_some_and(is_device_lost_hresult) {
                return Ok(SurfaceStatus::NeedsRecreate(err));
            }
            return Err(err);
        }

        // SAFETY: `swap_chain` is valid on the UI thread; sync interval 0 presents immediately.
        let hr = unsafe { swap_chain.Present(0, DXGI_PRESENT(0)) };
        if hr.is_err() {
            let err = AppError::win32(
                "IDXGISwapChain1::Present(overlay)",
                windows::core::Error::from_hresult(hr),
            );
            if is_device_lost_hresult(hr) {
                return Ok(SurfaceStatus::NeedsRecreate(err));
            }
            return Err(err);
        }

        Ok(SurfaceStatus::Ok)
    }

    /// Detaches any target and releases the back-buffer bitmap before the swap chain.
    pub fn shutdown(mut self, render_ctx: &RenderContext) {
        render_ctx.set_target(None);
        self.release_resources();
    }

    fn release_resources(&mut self) {
        if self.target_bitmap.take().is_some() {
            log_debug!("DXGI back-buffer Direct2D target bitmap released");
        }
        if self.swap_chain.take().is_some() {
            log_debug!("DXGI composition swap chain released");
        }
    }
}

impl Drop for CompositionSwapChain {
    fn drop(&mut self) {
        self.release_resources();
    }
}

fn clamp_surface_size(size_px: SizePx) -> SizePx {
    SizePx::new(size_px.width.max(1), size_px.height.max(1))
}

fn create_target_bitmap(
    swap_chain: &IDXGISwapChain1,
    render_ctx: &RenderContext,
    dpi: u32,
) -> Result<ID2D1Bitmap1> {
    // SAFETY: Back buffer 0 exists for flip-sequential swap chains with `BufferCount >= 2`.
    let surface: IDXGISurface = unsafe { swap_chain.GetBuffer(0) }
        .map_err(|e| AppError::win32("IDXGISwapChain1::GetBuffer(0)", e))?;
    render_ctx.create_bitmap_target_from_surface(&surface, dpi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_zero_dimensions_to_one() {
        assert_eq!(clamp_surface_size(SizePx::new(0, 0)), SizePx::new(1, 1));
        assert_eq!(clamp_surface_size(SizePx::new(0, 420)), SizePx::new(1, 420));
        assert_eq!(
            clamp_surface_size(SizePx::new(900, 550)),
            SizePx::new(900, 550)
        );
    }
}
