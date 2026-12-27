//! Graphics layer: D3D11/DXGI device, composition swap chain, Direct2D, DirectWrite, and
//! DirectComposition visual binding.

mod bitmap;
pub mod d2d;
pub mod dcomp;
pub mod device;
pub mod swapchain;
pub mod theme;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

use crate::error::{AppError, Result};
use crate::gfx::d2d::RenderContext;
use crate::gfx::dcomp::CompositionSurface;
use crate::gfx::device::{DriverType, GraphicsDevice};
use crate::gfx::swapchain::{CompositionSwapChain, SurfaceStatus};
use crate::gfx::theme::Theme;
use crate::log_warn;
use crate::platform::dpi::SizePx;
use crate::ui::WindowChrome;
pub use bitmap::GpuBitmap;

/// Owns the full UI-thread graphics stack with explicit teardown ordering and recovery.
pub struct GraphicsStack {
    editor_image: Option<GpuBitmap>,
    dcomp: Option<CompositionSurface>,
    swap_chain: Option<CompositionSwapChain>,
    render_ctx: Option<RenderContext>,
    device: Option<GraphicsDevice>,
    hwnd: HWND,
    last_size_px: SizePx,
    last_dpi: u32,
    desktop_surface: bool,
}

impl GraphicsStack {
    /// Tries the complete hardware rendering path before the complete WARP path.
    pub fn create(hwnd: HWND, size: SizePx, dpi: u32) -> Result<Self> {
        initialize_with_fallback(|driver| Self::create_for_driver(driver, hwnd, size, dpi, false))
    }

    pub fn create_for_desktop(hwnd: HWND, size: SizePx, dpi: u32) -> Result<Self> {
        initialize_with_fallback(|driver| Self::create_for_driver(driver, hwnd, size, dpi, true))
    }

    fn create_for_driver(
        driver: DriverType,
        hwnd: HWND,
        size: SizePx,
        dpi: u32,
        desktop_surface: bool,
    ) -> Result<Self> {
        let device = GraphicsDevice::create(driver)?;
        device.check_device_health()?;
        Self::from_device_for_hwnd(device, hwnd, size, dpi, desktop_surface)
    }

    fn from_device_for_hwnd(
        device: GraphicsDevice,
        hwnd: HWND,
        initial_size_px: SizePx,
        dpi: u32,
        desktop_surface: bool,
    ) -> Result<Self> {
        let dxgi_device = device.dxgi_device().ok_or_else(|| {
            AppError::message("GraphicsStack::from_device_for_hwnd", "missing DXGI device")
        })?;
        let dxgi_factory = device.dxgi_factory().ok_or_else(|| {
            AppError::message(
                "GraphicsStack::from_device_for_hwnd",
                "missing DXGI factory",
            )
        })?;

        let render_ctx = RenderContext::create(dxgi_device, device.debug_layer_enabled())?;
        let limit = device
            .maximum_texture_size()
            .min(render_ctx.maximum_bitmap_size()?);
        let surface_size = if desktop_surface {
            bounded_surface(initial_size_px, limit)?
        } else {
            validate_surface(initial_size_px, limit)?;
            initial_size_px
        };
        let swap_chain = CompositionSwapChain::create(
            dxgi_factory,
            dxgi_device,
            &render_ctx,
            surface_size,
            dpi,
        )?;
        let raw_swap_chain = swap_chain.swap_chain().ok_or_else(|| {
            AppError::message("GraphicsStack::from_device_for_hwnd", "missing swap chain")
        })?;
        let dcomp = CompositionSurface::create(
            dxgi_device,
            hwnd,
            raw_swap_chain,
            surface_size,
            initial_size_px,
        )?;

        Ok(Self {
            editor_image: None,
            dcomp: Some(dcomp),
            swap_chain: Some(swap_chain),
            render_ctx: Some(render_ctx),
            device: Some(device),
            hwnd,
            last_size_px: initial_size_px,
            last_dpi: dpi,
            desktop_surface,
        })
    }

    pub fn summary(&self) -> String {
        match self.device.as_ref() {
            Some(device) => format!("{} + D2D/DWrite + DComp", device.summary()),
            None => "graphics shut down".to_owned(),
        }
    }

    /// Drops the uploaded source when a new capture replaces the editor document.
    pub fn reset_editor_image(&mut self) {
        self.editor_image = None;
    }

    pub fn present_editor_frame(
        &mut self,
        theme: &Theme,
        chrome: &WindowChrome,
        editor: &crate::editor::Editor,
    ) -> Result<()> {
        self.ensure_ready()?;
        for attempt in 0..2 {
            if self.editor_image.is_none() {
                match self.create_snapshot_bitmap(&editor.doc.bitmap) {
                    Ok(bitmap) => self.editor_image = Some(bitmap),
                    Err(err) if attempt == 0 && is_graphics_lost(&err) => {
                        self.recreate_all(self.last_size_px, self.last_dpi)?;
                        continue;
                    }
                    Err(err) => return Err(err),
                }
            }
            let (Some(sc), Some(ctx), Some(image)) = (
                self.swap_chain.as_ref(),
                self.render_ctx.as_ref(),
                self.editor_image.as_ref(),
            ) else {
                return Err(AppError::message(
                    "editor present",
                    "graphics stack shut down",
                ));
            };
            match sc.draw_editor_and_present(ctx, theme, chrome, editor, image)? {
                SurfaceStatus::Ok | SurfaceStatus::Skipped => return Ok(()),
                SurfaceStatus::NeedsRecreate(err) if attempt == 1 => return Err(err),
                SurfaceStatus::NeedsRecreate(err) => {
                    log_warn!("editor device lost ({err}); recreating graphics");
                    self.recreate_all(self.last_size_px, self.last_dpi)?;
                }
            }
        }
        unreachable!()
    }

    /// Resizes the composition swap chain and recreates the Direct2D target on size/DPI changes.
    pub fn resize(&mut self, size_px: SizePx, dpi: u32) -> Result<()> {
        if size_px.width == 0 || size_px.height == 0 {
            return Ok(());
        }
        self.last_size_px = size_px;
        self.last_dpi = dpi;
        if self.device.is_none() {
            return self.recreate_all(size_px, dpi);
        }
        let limit = match (&self.device, &self.render_ctx) {
            (Some(device), Some(ctx)) => device
                .maximum_texture_size()
                .min(ctx.maximum_bitmap_size()?),
            _ => return Err(AppError::message("graphics resize", "graphics unavailable")),
        };
        if self.desktop_surface {
            return self.recreate_all(size_px, dpi);
        }
        validate_surface(size_px, limit)?;
        let status = match (self.swap_chain.as_mut(), self.render_ctx.as_ref()) {
            (Some(sc), Some(ctx)) => sc.resize(ctx, size_px, dpi)?,
            _ => {
                return Err(AppError::message(
                    "GraphicsStack::resize",
                    "graphics stack already shut down",
                ));
            }
        };

        match status {
            SurfaceStatus::Ok => {
                if let Some(dcomp) = self.dcomp.as_ref() {
                    dcomp.commit()?;
                }
            }
            SurfaceStatus::Skipped => {}
            SurfaceStatus::NeedsRecreate(err) => {
                log_warn!("graphics resource lost during resize ({err}); recreating stack");
                self.recreate_all(size_px, dpi)?;
            }
        }

        Ok(())
    }

    /// Renders a solid Direct2D clear plus centered DirectWrite text and presents via DXGI.
    pub fn present_status_frame(
        &mut self,
        bg_color: D2D1_COLOR_F,
        text_color: D2D1_COLOR_F,
        text: &str,
    ) -> Result<()> {
        self.ensure_ready()?;
        let status = match (self.swap_chain.as_ref(), self.render_ctx.as_ref()) {
            (Some(sc), Some(ctx)) => sc.draw_status_and_present(ctx, bg_color, text_color, text)?,
            _ => {
                return Err(AppError::message(
                    "GraphicsStack::present_status_frame",
                    "graphics stack already shut down",
                ));
            }
        };

        if let SurfaceStatus::NeedsRecreate(err) = status {
            log_warn!("graphics resource lost during present ({err}); recreating stack");
            self.recreate_all(self.last_size_px, self.last_dpi)?;
            if let (Some(sc), Some(ctx)) = (self.swap_chain.as_ref(), self.render_ctx.as_ref())
                && let SurfaceStatus::NeedsRecreate(retry_err) =
                    sc.draw_status_and_present(ctx, bg_color, text_color, text)?
            {
                return Err(retry_err);
            }
        }

        Ok(())
    }

    /// Renders the custom title-bar window shell with Direct2D/DirectWrite and presents.
    pub fn present_shell_frame(
        &mut self,
        theme: &Theme,
        chrome: &WindowChrome,
        body_text: &str,
    ) -> Result<()> {
        self.ensure_ready()?;
        let status = match (self.swap_chain.as_ref(), self.render_ctx.as_ref()) {
            (Some(sc), Some(ctx)) => sc.draw_shell_and_present(ctx, theme, chrome, body_text)?,
            _ => {
                return Err(AppError::message(
                    "GraphicsStack::present_shell_frame",
                    "graphics stack already shut down",
                ));
            }
        };

        if let SurfaceStatus::NeedsRecreate(err) = status {
            log_warn!("graphics resource lost during shell present ({err}); recreating stack");
            self.recreate_all(self.last_size_px, self.last_dpi)?;
            if let (Some(sc), Some(ctx)) = (self.swap_chain.as_ref(), self.render_ctx.as_ref())
                && let SurfaceStatus::NeedsRecreate(retry_err) =
                    sc.draw_shell_and_present(ctx, theme, chrome, body_text)?
            {
                return Err(retry_err);
            }
        }

        Ok(())
    }

    /// Uploads a canonical `Bitmap` to a GPU Direct2D bitmap for fast overlay painting.
    pub fn create_snapshot_bitmap(&self, bitmap: &crate::image::Bitmap) -> Result<GpuBitmap> {
        let ctx = self.render_ctx.as_ref().ok_or_else(|| {
            AppError::message(
                "GraphicsStack::create_snapshot_bitmap",
                "render context already shut down",
            )
        })?;
        let device = self
            .device
            .as_ref()
            .ok_or_else(|| AppError::message("GPU bitmap", "missing device"))?;
        GpuBitmap::upload(
            ctx,
            bitmap,
            device
                .maximum_texture_size()
                .min(ctx.maximum_bitmap_size()?),
        )
    }

    /// The desktop preview may be smaller than the physical desktop. The
    /// original CPU image is retained for selection, editing and saving.
    pub fn create_desktop_bitmap(&self, bitmap: &crate::image::Bitmap) -> Result<GpuBitmap> {
        let surface = self
            .swap_chain
            .as_ref()
            .ok_or_else(|| AppError::message("desktop preview", "graphics unavailable"))?
            .size_px();
        let logical = SizePx::new(bitmap.width(), bitmap.height());
        if surface == logical {
            return self.create_snapshot_bitmap(bitmap);
        }
        let preview = bitmap.preview(surface.width, surface.height)?;
        let mut gpu = self.create_snapshot_bitmap(&preview)?;
        gpu.set_logical_size(logical);
        Ok(gpu)
    }

    /// Renders a frozen-frame selection overlay pass and presents immediately.
    pub fn present_overlay_frame(
        &mut self,
        snapshot: &GpuBitmap,
        params: &crate::gfx::d2d::OverlayDrawParams<'_>,
    ) -> Result<()> {
        let status = match (self.swap_chain.as_ref(), self.render_ctx.as_ref()) {
            (Some(sc), Some(ctx)) => {
                sc.draw_overlay_and_present(ctx, snapshot, self.last_size_px, params)?
            }
            _ => {
                return Err(AppError::message(
                    "GraphicsStack::present_overlay_frame",
                    "graphics stack already shut down",
                ));
            }
        };

        if let SurfaceStatus::NeedsRecreate(err) = status {
            return Err(err);
        }

        Ok(())
    }

    /// Explicitly tears down resources in reverse dependency order and recreates the stack.
    pub fn recreate_all(&mut self, size_px: SizePx, dpi: u32) -> Result<()> {
        let hwnd = self.hwnd;
        self.last_size_px = size_px;
        self.last_dpi = dpi;
        self.release_resources();
        let rebuilt = initialize_with_fallback(|driver| {
            Self::create_for_driver(driver, hwnd, size_px, dpi, self.desktop_surface)
        })?;
        *self = rebuilt;
        Ok(())
    }

    fn ensure_ready(&mut self) -> Result<()> {
        if self.device.is_none() {
            self.recreate_all(self.last_size_px, self.last_dpi)?;
        }
        Ok(())
    }

    /// Explicitly releases DirectComposition -> swap chain -> D2D/DWrite -> D3D11/DXGI in order.
    pub fn shutdown(mut self) {
        self.release_resources();
    }

    fn release_resources(&mut self) {
        self.editor_image = None;
        let dcomp = self.dcomp.take();
        let swap_chain = self.swap_chain.take();
        let render_ctx = self.render_ctx.take();
        let device = self.device.take();

        // Detach visual tree from swap chain before releasing the swap chain itself.
        if let Some(dcomp) = dcomp {
            dcomp.shutdown();
        }
        if let Some(sc) = swap_chain {
            if let Some(ctx) = render_ctx.as_ref() {
                sc.shutdown(ctx);
            } else {
                drop(sc);
            }
        }
        if let Some(ctx) = render_ctx {
            ctx.shutdown();
        }
        if let Some(dev) = device {
            dev.shutdown();
        }
    }
}

fn is_graphics_lost(err: &AppError) -> bool {
    d2d::is_recreate_target_error(err) || err.hresult().is_some_and(device::is_device_lost_hresult)
}

impl Drop for GraphicsStack {
    fn drop(&mut self) {
        self.release_resources();
    }
}

fn initialize_with_fallback<T>(mut attempt: impl FnMut(DriverType) -> Result<T>) -> Result<T> {
    match attempt(DriverType::Hardware) {
        Ok(stack) => Ok(stack),
        Err(hardware) => {
            log_warn!("hardware graphics initialization failed ({hardware}); trying WARP");
            attempt(DriverType::Warp).map_err(|warp| {
                AppError::message(
                    "graphics initialization",
                    format!("hardware: {hardware}; WARP: {warp}"),
                )
            })
        }
    }
}

fn validate_surface(size: SizePx, limit: u32) -> Result<()> {
    if size.width == 0 || size.height == 0 || size.width > limit || size.height > limit {
        return Err(AppError::message(
            "graphics surface",
            format!(
                "{}x{} exceeds supported surface dimension {limit}",
                size.width, size.height
            ),
        ));
    }
    Ok(())
}

/// Keep the composition buffer within device limits. Selection and capture
/// coordinates remain in physical pixels; only the displayed preview scales.
fn bounded_surface(size: SizePx, limit: u32) -> Result<SizePx> {
    if limit == 0 || size.width == 0 || size.height == 0 {
        return Err(AppError::message(
            "desktop surface",
            "invalid size or device limit",
        ));
    }
    const MAX_PREVIEW_PIXELS: f64 = 32.0 * 1024.0 * 1024.0;
    let largest = size.width.max(size.height);
    let pixels = f64::from(size.width) * f64::from(size.height);
    if largest <= limit && pixels <= MAX_PREVIEW_PIXELS {
        return Ok(size);
    }
    let factor = (f64::from(limit) / f64::from(largest))
        .min((MAX_PREVIEW_PIXELS / pixels).sqrt())
        .min(1.0);
    let scale = |n: u32| (f64::from(n) * factor).floor().max(1.0) as u32;
    Ok(SizePx::new(scale(size.width), scale(size.height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exercise_rendering_path(driver: DriverType) -> Result<()> {
        use crate::platform::com::ComGuard;
        use crate::platform::window::{MainWindow, WindowConfig};

        let _com = ComGuard::new_sta()?;
        let window = MainWindow::create(
            &WindowConfig {
                class_name: "SnippingTool.GraphicsProbe",
                title: "Graphics verification",
                client_width_dip: 640,
                client_height_dip: 400,
                min_client_width_dip: 320,
                min_client_height_dip: 240,
            },
            None,
        )?;
        let mut stack = GraphicsStack::create_for_driver(
            driver,
            window.hwnd(),
            window.client_size_px(),
            window.dpi(),
            false,
        )?;
        window.show();
        stack.present_status_frame(
            D2D1_COLOR_F {
                r: 0.1,
                g: 0.1,
                b: 0.1,
                a: 1.0,
            },
            D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            "Graphics verification",
        )?;
        let mut bitmap = crate::image::Bitmap::new(7, 5)?;
        bitmap.force_opaque_alpha();
        let mut editor = crate::editor::Editor::new(bitmap);
        let view = editor.view(640.0, 400.0);
        editor.command(crate::editor::Command::Rotate, view);
        let source = std::sync::Arc::clone(&editor.doc.bitmap);
        let ctx = stack.render_ctx.as_ref().expect("live context");
        stack.editor_image = Some(GpuBitmap::upload(ctx, &source, 3)?);
        let chrome = WindowChrome::new(640.0, 400.0);
        stack.present_editor_frame(&Theme::dark(), &chrome, &editor)?;
        let wide = crate::image::Bitmap::new(20_000, 2)?;
        drop(stack.create_snapshot_bitmap(&wide)?);
        // Exercise the same teardown/rebuild path used after device loss.
        stack.recreate_all(window.client_size_px(), window.dpi())?;
        assert!(std::sync::Arc::ptr_eq(&source, &editor.doc.bitmap));
        assert_eq!(editor.doc.state.turns, 1);
        assert!(editor.doc.can_undo());
        stack.present_editor_frame(&Theme::dark(), &chrome, &editor)?;
        stack
            .dcomp
            .as_ref()
            .expect("live composition")
            .wait_for_commit()?;
        stack
            .device
            .as_ref()
            .expect("live device")
            .check_device_health()?;
        eprintln!("{driver}: {}", stack.summary());
        stack.shutdown();
        let desktop = SizePx::new(20_000, 16);
        let mut stack = GraphicsStack::create_for_driver(driver, window.hwnd(), desktop, 96, true)?;
        let source = crate::image::Bitmap::new(desktop.width, desktop.height)?;
        let gpu = stack.create_desktop_bitmap(&source)?;
        let bounds = crate::image::RectPx::new(0, 0, desktop.width, desktop.height);
        let monitor = crate::overlay::MonitorRect {
            bounds_px: bounds,
            dpi: 96,
        };
        let toolbar =
            crate::overlay::ToolbarLayout::compute(crate::image::PointPx::new(0, 0), monitor);
        let params = d2d::OverlayDrawParams {
            mode: crate::overlay::SelectionMode::Rectangular,
            active_dpi: 96,
            active_monitor_local: bounds,
            highlight_rect: Some(crate::image::RectPx::new(1, 1, 100, 10)),
            show_handles: true,
            freeform_points: &[],
            toolbar: &toolbar,
            hovered_button: None,
            dim_color: D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.5,
            },
            accent_color: D2D1_COLOR_F {
                r: 0.0,
                g: 0.5,
                b: 1.0,
                a: 1.0,
            },
        };
        stack.present_overlay_frame(&gpu, &params)?;
        stack
            .dcomp
            .as_ref()
            .expect("live composition")
            .wait_for_commit()?;
        drop(gpu);
        stack.shutdown();
        Ok(())
    }

    #[test]
    fn bounds_large_desktop_surfaces() {
        assert_eq!(
            bounded_surface(SizePx::new(3840, 2160), 8192).unwrap(),
            SizePx::new(3840, 2160)
        );
        let size = bounded_surface(SizePx::new(32_000, 12_000), 8192).unwrap();
        assert_eq!(size.width, 8192);
        assert!(size.height <= 8192);
        let size = bounded_surface(SizePx::new(16_000, 16_000), 16384).unwrap();
        assert!(u64::from(size.width) * u64::from(size.height) <= 32 * 1024 * 1024);
        assert!(bounded_surface(SizePx::new(1, 1), 0).is_err());
        assert!(validate_surface(SizePx::new(8193, 1), 8192).is_err());
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn hardware_rendering_path() -> Result<()> {
        exercise_rendering_path(DriverType::Hardware)
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop and WARP"]
    fn warp_rendering_path() -> Result<()> {
        exercise_rendering_path(DriverType::Warp)
    }

    #[test]
    fn fallback_retries_only_after_hardware_failure() {
        let mut attempts = Vec::new();
        let result = initialize_with_fallback(|driver| {
            attempts.push(driver);
            if driver == DriverType::Hardware {
                Err(AppError::message("hardware", "failed"))
            } else {
                Ok(42)
            }
        });
        assert_eq!(result.unwrap(), 42);
        assert_eq!(attempts, [DriverType::Hardware, DriverType::Warp]);
        assert_eq!(initialize_with_fallback(|_| Ok(7)).unwrap(), 7);
    }

    #[test]
    fn fallback_reports_both_errors() {
        let result: Result<()> =
            initialize_with_fallback(|driver| Err(AppError::message("driver", driver.to_string())));
        let message = result.unwrap_err().to_string();
        assert!(message.contains("Hardware") && message.contains("WARP"));
    }
}
