//! Direct2D and DirectWrite factory/device/context ownership (UI thread only).

mod editor;

use std::mem::ManuallyDrop;

use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_COMBINE_MODE_EXCLUDE, D2D1_DEBUG_LEVEL_INFORMATION,
    D2D1_DEBUG_LEVEL_NONE, D2D1_DEFAULT_FLATTENING_TOLERANCE, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_OPTIONS,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Bitmap1,
    ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1Image, ID2D1LinearGradientBrush,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::core::{HRESULT, Interface, w};

use crate::error::{AppError, Result};
use crate::gfx::theme::{Theme, rgba};
use crate::image::{Bitmap, PointPx, RectPx};
use crate::overlay::{SelectionMode, ToolbarButton, ToolbarLayout};
use crate::platform::dpi::SizePx;
use crate::ui::{TITLE_BAR_HEIGHT_DIP, TitleBarControl, WindowChrome};
use crate::{log_debug, log_info};

/// Direct2D error indicating the render target or underlying device must be recreated.
pub const D2DERR_RECREATE_TARGET: HRESULT = HRESULT(0x8899_000C_u32 as i32);

/// Parameters for painting a single frozen-frame selection overlay pass (in physical pixels).
pub struct OverlayDrawParams<'a> {
    pub mode: SelectionMode,
    pub active_dpi: u32,
    pub active_monitor_local: RectPx,
    pub highlight_rect: Option<RectPx>,
    pub show_handles: bool,
    pub freeform_points: &'a [PointPx],
    pub toolbar: &'a ToolbarLayout,
    pub hovered_button: Option<ToolbarButton>,
    pub dim_color: D2D1_COLOR_F,
    pub accent_color: D2D1_COLOR_F,
}

/// UI-thread-owned Direct2D factory/device/context and DirectWrite factory.
pub struct RenderContext {
    title_gradient: Option<ID2D1LinearGradientBrush>,
    heading_format: Option<IDWriteTextFormat>,
    title_format: Option<IDWriteTextFormat>,
    status_format: Option<IDWriteTextFormat>,
    d2d_context: Option<ID2D1DeviceContext>,
    d2d_device: Option<ID2D1Device>,
    d2d_factory: Option<ID2D1Factory1>,
    dwrite_factory: Option<IDWriteFactory>,
}

fn draw_file_bar(
    context: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    format: &IDWriteTextFormat,
    editor: bool,
    chrome: &WindowChrome,
) {
    // SAFETY: Called during a paired draw on the owning UI thread.
    unsafe {
        for (action, label, r) in crate::ui::file_bar::buttons(editor) {
            let rect = D2D_RECT_F {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            };
            let rounded = D2D1_ROUNDED_RECT {
                rect,
                radiusX: 7.0,
                radiusY: 7.0,
            };
            let hover = chrome.pointer().is_some_and(|(x, y)| r.contains(x, y));
            let primary = action == crate::ui::file_bar::Action::New;
            brush.SetColor(&match (primary, hover, chrome.body_pressed()) {
                (_, true, true) => rgba(34, 82, 124, 1.0),
                (true, true, _) => rgba(35, 138, 220, 1.0),
                (true, _, _) => rgba(17, 105, 180, 1.0),
                (_, true, _) => rgba(67, 77, 91, 1.0),
                _ => rgba(45, 53, 65, 1.0),
            });
            context.FillRoundedRectangle(&rounded, brush);
            brush.SetColor(&rgba(220, 235, 255, 0.19));
            context.DrawRoundedRectangle(&rounded, brush, 1.0, None);
            brush.SetColor(&D2D1_COLOR_F {
                r: 0.95,
                g: 0.95,
                b: 0.95,
                a: 1.0,
            });
            let wide: Vec<u16> = label.encode_utf16().collect();
            context.DrawText(
                &wide,
                format,
                &rect,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

impl RenderContext {
    /// Initializes Direct2D bound to `dxgi_device` and a shared DirectWrite factory.
    pub fn create(dxgi_device: &IDXGIDevice, enable_debug_layer: bool) -> Result<Self> {
        let factory_options = D2D1_FACTORY_OPTIONS {
            debugLevel: if enable_debug_layer {
                D2D1_DEBUG_LEVEL_INFORMATION
            } else {
                D2D1_DEBUG_LEVEL_NONE
            },
        };

        // SAFETY: Single-threaded factory owned exclusively by the UI thread.
        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, Some(&factory_options)) }
                .map_err(|e| AppError::win32("D2D1CreateFactory", e))?;

        // SAFETY: `dxgi_device` was created with `D3D11_CREATE_DEVICE_BGRA_SUPPORT`.
        let d2d_device = unsafe { d2d_factory.CreateDevice(dxgi_device) }
            .map_err(|e| AppError::win32("ID2D1Factory1::CreateDevice", e))?;

        // SAFETY: `d2d_device` is valid; immediate context stays on the UI thread.
        let d2d_context =
            unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }
                .map_err(|e| AppError::win32("ID2D1Device::CreateDeviceContext", e))?;

        // SAFETY: Shared DirectWrite factory is supported on all Windows 10 builds.
        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .map_err(|e| AppError::win32("DWriteCreateFactory", e))?;

        // Verify DirectWrite text-format creation with a Windows 10 guaranteed system font.
        // SAFETY: Valid constant wide strings and font parameters.
        let status_format = unsafe {
            dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                14.0,
                w!("en-us"),
            )
        }
        .map_err(|e| AppError::win32("IDWriteFactory::CreateTextFormat(Segoe UI)", e))?;
        // SAFETY: `status_format` is a live `IDWriteTextFormat`.
        unsafe {
            let _ = status_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = status_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let title_format = unsafe {
            dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                12.0,
                w!("en-us"),
            )
        }
        .map_err(|e| AppError::win32("IDWriteFactory::CreateTextFormat(title)", e))?;
        // SAFETY: `title_format` is a live `IDWriteTextFormat`.
        unsafe {
            let _ = title_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        log_info!(
            "Direct2D + DirectWrite initialized (d2d_debug={}, dwrite_font='Segoe UI')",
            enable_debug_layer
        );

        let heading_format = unsafe {
            dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                28.0,
                w!("en-us"),
            )
        }
        .map_err(|e| AppError::win32("heading text format", e))?;
        unsafe {
            let _ = heading_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = heading_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }
        let title_gradient = unsafe {
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: rgba(49, 59, 74, 1.0),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: rgba(33, 39, 49, 1.0),
                },
            ];
            windows::Win32::Graphics::Direct2D::ID2D1RenderTarget::CreateGradientStopCollection(
                &d2d_context,
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            )
            .and_then(|collection| {
                d2d_context.CreateLinearGradientBrush(
                    &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: Vector2 { x: 0.0, y: 0.0 },
                        endPoint: Vector2 {
                            x: 0.0,
                            y: TITLE_BAR_HEIGHT_DIP,
                        },
                    },
                    None,
                    &collection,
                )
            })
            .ok()
        };
        Ok(Self {
            title_gradient,
            heading_format: Some(heading_format),
            title_format: Some(title_format),
            status_format: Some(status_format),
            d2d_context: Some(d2d_context),
            d2d_device: Some(d2d_device),
            d2d_factory: Some(d2d_factory),
            dwrite_factory: Some(dwrite_factory),
        })
    }

    pub fn d2d_factory(&self) -> Option<&ID2D1Factory1> {
        self.d2d_factory.as_ref()
    }

    pub fn d2d_device(&self) -> Option<&ID2D1Device> {
        self.d2d_device.as_ref()
    }

    pub fn d2d_context(&self) -> Option<&ID2D1DeviceContext> {
        self.d2d_context.as_ref()
    }

    pub fn dwrite_factory(&self) -> Option<&IDWriteFactory> {
        self.dwrite_factory.as_ref()
    }

    /// Creates a premultiplied BGRA8 Direct2D render-target bitmap wrapping a DXGI surface.
    pub fn create_bitmap_target_from_surface(
        &self,
        surface: &IDXGISurface,
        dpi: u32,
    ) -> Result<ID2D1Bitmap1> {
        let context = self.d2d_context.as_ref().ok_or_else(|| {
            AppError::message(
                "RenderContext::create_bitmap_target_from_surface",
                "Direct2D context already shut down",
            )
        })?;

        let dpi_f = effective_dpi_f32(dpi);
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi_f,
            dpiY: dpi_f,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            colorContext: ManuallyDrop::new(None),
        };

        // SAFETY: `surface` is a valid BGRA8 DXGI swap-chain buffer and `props` matches its format.
        unsafe { context.CreateBitmapFromDxgiSurface(surface, Some(&props)) }
            .map_err(|e| AppError::win32("ID2D1DeviceContext::CreateBitmapFromDxgiSurface", e))
    }

    /// Sets the DPI used by the Direct2D device context.
    pub fn set_dpi(&self, dpi: u32) {
        if let Some(context) = self.d2d_context.as_ref() {
            let dpi_f = effective_dpi_f32(dpi);
            // SAFETY: `context` is valid on the owning UI thread.
            unsafe { context.SetDpi(dpi_f, dpi_f) };
        }
    }

    /// Sets or clears the current Direct2D target image.
    pub fn set_target(&self, target: Option<&ID2D1Bitmap1>) {
        if let Some(context) = self.d2d_context.as_ref() {
            match target {
                Some(bitmap) => {
                    // `ID2D1Bitmap1` derives from `ID2D1Image`, so this cast cannot fail.
                    let image: ID2D1Image = bitmap
                        .cast()
                        .expect("ID2D1Bitmap1 must implement ID2D1Image");
                    // SAFETY: Binding a target bitmap created from this device context.
                    unsafe { context.SetTarget(&image) };
                }
                None => {
                    // SAFETY: Clearing the active render target.
                    unsafe { context.SetTarget(None) };
                }
            }
        }
    }

    /// Clears the provided target bitmap via `BeginDraw`/`Clear`/`EndDraw`.
    ///
    /// Returns `Ok(())` on success; callers should inspect `is_recreate_target_error` on `Err`.
    pub fn clear_target(&self, target: &ID2D1Bitmap1, dpi: u32, color: D2D1_COLOR_F) -> Result<()> {
        let context = self.d2d_context.as_ref().ok_or_else(|| {
            AppError::message(
                "RenderContext::clear_target",
                "Direct2D context already shut down",
            )
        })?;

        self.set_target(Some(target));
        self.set_dpi(dpi);

        // SAFETY: Paired `BeginDraw`/`EndDraw` on the UI thread with a valid bound target bitmap.
        let end_result = unsafe {
            context.BeginDraw();
            context.Clear(Some(&color));
            context.EndDraw(None, None)
        };

        // Always detach target so subsequent swap-chain resize cannot hit stale references.
        self.set_target(None);

        end_result.map_err(|e| AppError::win32("ID2D1DeviceContext::EndDraw", e))
    }

    /// Clears `target` and draws a centered DirectWrite text string in DIP coordinates.
    pub fn draw_status_target(
        &self,
        target: &ID2D1Bitmap1,
        size_px: SizePx,
        dpi: u32,
        bg_color: D2D1_COLOR_F,
        text_color: D2D1_COLOR_F,
        text: &str,
    ) -> Result<()> {
        let context = self.d2d_context.as_ref().ok_or_else(|| {
            AppError::message(
                "RenderContext::draw_status_target",
                "Direct2D context already shut down",
            )
        })?;
        let text_format = self.status_format.as_ref().ok_or_else(|| {
            AppError::message(
                "RenderContext::draw_status_target",
                "DirectWrite text format already shut down",
            )
        })?;

        let dpi_f = effective_dpi_f32(dpi);
        let width_dip = size_px.width as f32 * 96.0 / dpi_f;
        let height_dip = size_px.height as f32 * 96.0 / dpi_f;
        let layout_rect = D2D_RECT_F {
            left: 16.0,
            top: 0.0,
            right: (width_dip - 16.0).max(16.0),
            bottom: height_dip,
        };
        let wide: Vec<u16> = text.encode_utf16().collect();

        // SAFETY: `context` is valid on the UI thread and `text_color` points to stack data.
        let brush = unsafe { context.CreateSolidColorBrush(&text_color, None) }
            .map_err(|e| AppError::win32("ID2D1DeviceContext::CreateSolidColorBrush", e))?;

        self.set_target(Some(target));
        self.set_dpi(dpi);

        // SAFETY: Paired `BeginDraw`/`EndDraw` on the UI thread with valid target, brush, and
        // text format.
        let end_result = unsafe {
            context.BeginDraw();
            context.Clear(Some(&bg_color));
            context.DrawText(
                &wide,
                text_format,
                &layout_rect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            context.EndDraw(None, None)
        };

        // Always detach target so subsequent swap-chain resize cannot hit stale references.
        self.set_target(None);

        end_result.map_err(|e| AppError::win32("ID2D1DeviceContext::EndDraw", e))
    }

    /// Renders the custom dark-themed title bar, native window controls, and minimal body area.
    pub fn draw_shell_target(
        &self,
        target: &ID2D1Bitmap1,
        size_px: SizePx,
        dpi: u32,
        theme: &Theme,
        chrome: &WindowChrome,
        body_text: &str,
    ) -> Result<()> {
        let context = self.d2d_context.as_ref().ok_or_else(|| {
            AppError::message(
                "RenderContext::draw_shell_target",
                "Direct2D context already shut down",
            )
        })?;
        let title_format = self.title_format.as_ref().ok_or_else(|| {
            AppError::message(
                "RenderContext::draw_shell_target",
                "DirectWrite title format already shut down",
            )
        })?;
        let status_format = self.status_format.as_ref().ok_or_else(|| {
            AppError::message(
                "RenderContext::draw_shell_target",
                "DirectWrite status format already shut down",
            )
        })?;

        let dpi_f = effective_dpi_f32(dpi);
        let width_dip = size_px.width as f32 * 96.0 / dpi_f;
        let height_dip = size_px.height as f32 * 96.0 / dpi_f;

        let title_bg = if chrome.is_active() {
            theme.titlebar_bg
        } else {
            theme.titlebar_inactive_bg
        };
        let title_fg = if chrome.is_active() {
            theme.text_primary
        } else {
            theme.text_inactive
        };

        let title_bar_rect = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: width_dip,
            bottom: TITLE_BAR_HEIGHT_DIP,
        };
        let divider_rect = D2D_RECT_F {
            left: 0.0,
            top: TITLE_BAR_HEIGHT_DIP - 1.0,
            right: width_dip,
            bottom: TITLE_BAR_HEIGHT_DIP,
        };
        let title_text_rect = D2D_RECT_F {
            left: 38.0,
            top: 0.0,
            right: (width_dip - 146.0).max(38.0),
            bottom: TITLE_BAR_HEIGHT_DIP,
        };
        let title_wide: Vec<u16> = "Snipping Tool".encode_utf16().collect();
        let body_wide: Vec<u16> = body_text.encode_utf16().collect();

        // SAFETY: `context` is valid on the owning UI thread; color pointers point to stack values.
        let brush = unsafe { context.CreateSolidColorBrush(&title_fg, None) }
            .map_err(|e| AppError::win32("ID2D1DeviceContext::CreateSolidColorBrush", e))?;

        self.set_target(Some(target));
        self.set_dpi(dpi);

        // SAFETY: Paired `BeginDraw`/`EndDraw` on the UI thread with valid target, brush, and
        // DirectWrite text formats.
        let end_result = unsafe {
            context.BeginDraw();
            context.Clear(Some(&theme.window_bg));

            // Title bar surface and subtle bottom hairline.
            brush.SetColor(&title_bg);
            context.FillRectangle(&title_bar_rect, &brush);
            if chrome.is_active()
                && let Some(gradient) = &self.title_gradient
            {
                context.FillRectangle(&title_bar_rect, gradient);
            }
            brush.SetColor(&theme.titlebar_divider);
            context.FillRectangle(&divider_rect, &brush);

            // Minimal geometric crop-frame app mark (14x14 DIP) on the left of the title bar.
            let icon_rect = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 12.0,
                    top: 9.0,
                    right: 26.0,
                    bottom: 23.0,
                },
                radiusX: 3.0,
                radiusY: 3.0,
            };
            brush.SetColor(&theme.accent);
            context.FillRoundedRectangle(&icon_rect, &brush);
            brush.SetColor(&theme.close_hover_fg);
            let inner = D2D_RECT_F {
                left: 15.5,
                top: 12.5,
                right: 22.5,
                bottom: 19.5,
            };
            context.DrawRectangle(&inner, &brush, 1.2, None);

            // Application title text.
            brush.SetColor(&title_fg);
            context.DrawText(
                &title_wide,
                title_format,
                &title_text_rect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );

            // Caption buttons (Minimize, Maximize/Restore, Close).
            for ctrl in [
                TitleBarControl::Minimize,
                TitleBarControl::MaximizeRestore,
                TitleBarControl::Close,
            ] {
                let b = chrome.button_rect(ctrl);
                let btn_rect = D2D_RECT_F {
                    left: b.left,
                    top: b.top,
                    right: b.right,
                    bottom: b.bottom,
                };
                let is_pressed = chrome.pressed() == Some(ctrl);
                let is_hovered = chrome.hovered() == Some(ctrl);
                let is_close = ctrl == TitleBarControl::Close;

                if is_pressed {
                    let fill = if is_close {
                        &theme.close_pressed_bg
                    } else {
                        &theme.caption_pressed_bg
                    };
                    brush.SetColor(fill);
                    context.FillRectangle(&btn_rect, &brush);
                } else if is_hovered {
                    let fill = if is_close {
                        &theme.close_hover_bg
                    } else {
                        &theme.caption_hover_bg
                    };
                    brush.SetColor(fill);
                    context.FillRectangle(&btn_rect, &brush);
                }

                let fg = if is_close && (is_hovered || is_pressed) {
                    &theme.close_hover_fg
                } else {
                    &title_fg
                };
                brush.SetColor(fg);

                let cx = (b.left + b.right) * 0.5;
                let cy = (b.top + b.bottom) * 0.5;
                match ctrl {
                    TitleBarControl::Minimize => {
                        context.DrawLine(
                            Vector2 { x: cx - 5.0, y: cy },
                            Vector2 { x: cx + 5.0, y: cy },
                            &brush,
                            1.0,
                            None,
                        );
                    }
                    TitleBarControl::MaximizeRestore => {
                        if chrome.is_maximized() {
                            let back = D2D_RECT_F {
                                left: cx - 3.0,
                                top: cy - 5.0,
                                right: cx + 5.0,
                                bottom: cy + 3.0,
                            };
                            context.DrawRectangle(&back, &brush, 1.0, None);
                            let front = D2D_RECT_F {
                                left: cx - 5.0,
                                top: cy - 3.0,
                                right: cx + 3.0,
                                bottom: cy + 5.0,
                            };
                            brush.SetColor(&title_bg);
                            context.FillRectangle(&front, &brush);
                            brush.SetColor(fg);
                            context.DrawRectangle(&front, &brush, 1.0, None);
                        } else {
                            let box_rect = D2D_RECT_F {
                                left: cx - 5.0,
                                top: cy - 5.0,
                                right: cx + 5.0,
                                bottom: cy + 5.0,
                            };
                            context.DrawRectangle(&box_rect, &brush, 1.0, None);
                        }
                    }
                    TitleBarControl::Close => {
                        context.DrawLine(
                            Vector2 {
                                x: cx - 5.0,
                                y: cy - 5.0,
                            },
                            Vector2 {
                                x: cx + 5.0,
                                y: cy + 5.0,
                            },
                            &brush,
                            1.0,
                            None,
                        );
                        context.DrawLine(
                            Vector2 {
                                x: cx + 5.0,
                                y: cy - 5.0,
                            },
                            Vector2 {
                                x: cx - 5.0,
                                y: cy + 5.0,
                            },
                            &brush,
                            1.0,
                            None,
                        );
                    }
                }

                // Keyboard focus indicator.
                if chrome.focused_visible() == Some(ctrl) {
                    let focus_rect = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: b.left + 2.0,
                            top: b.top + 2.0,
                            right: b.right - 2.0,
                            bottom: b.bottom - 2.0,
                        },
                        radiusX: 3.0,
                        radiusY: 3.0,
                    };
                    brush.SetColor(&theme.focus_ring);
                    context.DrawRoundedRectangle(&focus_rect, &brush, 1.75, None);
                }
            }

            if !body_text.is_empty() {
                let bar = D2D_RECT_F {
                    left: 0.0,
                    top: 78.0,
                    right: width_dip,
                    bottom: 79.0,
                };
                brush.SetColor(&rgba(220, 235, 255, 0.12));
                context.FillRectangle(&bar, &brush);
                let cx = width_dip / 2.0;
                let cy = (height_dip + 78.0) / 2.0;
                let panel = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - 220.0,
                        top: cy - 85.0,
                        right: cx + 220.0,
                        bottom: cy + 85.0,
                    },
                    radiusX: 14.0,
                    radiusY: 14.0,
                };
                brush.SetColor(&rgba(0, 0, 0, 0.22));
                let mut shadow = panel;
                shadow.rect.top += 4.0;
                shadow.rect.bottom += 4.0;
                context.FillRoundedRectangle(&shadow, &brush);
                brush.SetColor(&rgba(38, 46, 58, 1.0));
                context.FillRoundedRectangle(&panel, &brush);
                brush.SetColor(&rgba(195, 219, 255, 0.20));
                context.DrawRoundedRectangle(&panel, &brush, 1.0, None);
                let sheen = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - 207.0,
                        top: cy - 83.0,
                        right: cx + 207.0,
                        bottom: cy - 79.0,
                    },
                    radiusX: 2.0,
                    radiusY: 2.0,
                };
                brush.SetColor(&rgba(122, 191, 255, 0.28));
                context.FillRoundedRectangle(&sheen, &brush);
                if let Some(heading) = &self.heading_format {
                    brush.SetColor(&theme.text_primary);
                    let title: Vec<u16> = "Ready to snip".encode_utf16().collect();
                    context.DrawText(
                        &title,
                        heading,
                        &D2D_RECT_F {
                            left: cx - 210.0,
                            top: cy - 65.0,
                            right: cx + 210.0,
                            bottom: cy - 15.0,
                        },
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                brush.SetColor(&theme.text_secondary);
                let hint: Vec<u16> = "Choose New snip or press N to select an area"
                    .encode_utf16()
                    .collect();
                context.DrawText(
                    &hint,
                    status_format,
                    &D2D_RECT_F {
                        left: cx - 212.0,
                        top: cy - 12.0,
                        right: cx + 212.0,
                        bottom: cy + 20.0,
                    },
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                context.DrawText(
                    &body_wide,
                    status_format,
                    &D2D_RECT_F {
                        left: cx - 210.0,
                        top: cy + 26.0,
                        right: cx + 210.0,
                        bottom: cy + 75.0,
                    },
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                draw_file_bar(context, &brush, status_format, false, chrome);
            }

            context.EndDraw(None, None)
        };

        // Always detach target so subsequent swap-chain resize cannot hit stale references.
        self.set_target(None);

        end_result.map_err(|e| AppError::win32("ID2D1DeviceContext::EndDraw", e))
    }

    /// Maximum bitmap dimension supported by this device context.
    pub fn maximum_bitmap_size(&self) -> Result<u32> {
        let context = self
            .d2d_context
            .as_ref()
            .ok_or_else(|| AppError::message("Direct2D limits", "context already shut down"))?;
        // SAFETY: The context is live on its owning thread.
        Ok(unsafe { context.GetMaximumBitmapSize() })
    }

    /// Upload a source rectangle directly from the canonical image without a CPU copy.
    pub(super) fn create_bitmap_tile(
        &self,
        bitmap: &Bitmap,
        bounds: RectPx,
    ) -> Result<ID2D1Bitmap1> {
        let context = self.d2d_context.as_ref().ok_or_else(|| {
            AppError::message(
                "RenderContext::create_snapshot_bitmap",
                "Direct2D context already shut down",
            )
        })?;
        if bounds.is_empty()
            || bounds.x < 0
            || bounds.y < 0
            || bounds.right() > i64::from(bitmap.width())
            || bounds.bottom() > i64::from(bitmap.height())
        {
            return Err(AppError::message(
                "GPU bitmap tile",
                "invalid source bounds",
            ));
        }
        let stride = u32::try_from(bitmap.stride())
            .map_err(|_| AppError::message("GPU bitmap tile", "stride exceeds Direct2D limit"))?;
        let offset = bounds.y as usize * bitmap.stride() + bounds.x as usize * 4;

        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            colorContext: ManuallyDrop::new(None),
        };
        let size = D2D_SIZE_U {
            width: bounds.width,
            height: bounds.height,
        };

        // SAFETY: `bitmap.pixels()` is validated to contain `height * stride` bytes matching
        // `DXGI_FORMAT_B8G8R8A8_UNORM` premultiplied format.
        unsafe {
            context.CreateBitmap(
                size,
                Some(bitmap.pixels()[offset..].as_ptr().cast()),
                stride,
                &props,
            )
        }
        .map_err(|e| AppError::win32("ID2D1DeviceContext::CreateBitmap(snapshot)", e))
    }

    /// Renders the frozen-frame multi-monitor selection overlay in exact physical pixels (96 DPI
    /// D2D coordinate space), scaling toolbar/hint typography by `params.active_dpi`.
    pub fn draw_overlay_target(
        &self,
        target: &ID2D1Bitmap1,
        snapshot: &crate::gfx::GpuBitmap,
        size_px: SizePx,
        surface_px: SizePx,
        params: &OverlayDrawParams<'_>,
    ) -> Result<()> {
        let context = self.d2d_context.as_ref().ok_or_else(|| {
            AppError::message(
                "RenderContext::draw_overlay_target",
                "Direct2D context already shut down",
            )
        })?;
        let d2d_factory = self.d2d_factory.as_ref().ok_or_else(|| {
            AppError::message(
                "RenderContext::draw_overlay_target",
                "Direct2D factory already shut down",
            )
        })?;
        let dwrite_factory = self.dwrite_factory.as_ref().ok_or_else(|| {
            AppError::message(
                "RenderContext::draw_overlay_target",
                "DirectWrite factory already shut down",
            )
        })?;

        let scale = effective_dpi_f32(params.active_dpi) / 96.0;
        let font_size_px = 13.0 * scale;
        // SAFETY: Constant font family/locale strings.
        let label_format = unsafe {
            dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size_px,
                w!("en-us"),
            )
        }
        .map_err(|e| AppError::win32("CreateTextFormat(overlay)", e))?;
        // SAFETY: `label_format` is live.
        unsafe {
            let _ = label_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = label_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let white = D2D1_COLOR_F {
            r: 0.96,
            g: 0.96,
            b: 0.96,
            a: 1.0,
        };
        let toolbar_bg = D2D1_COLOR_F {
            r: 0.14,
            g: 0.14,
            b: 0.14,
            a: 0.96,
        };
        let toolbar_border = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.16,
        };
        let btn_hover = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.12,
        };
        let btn_active = D2D1_COLOR_F {
            r: 0.0,
            g: 0.47,
            b: 0.83,
            a: 1.0,
        };
        let cancel_hover = D2D1_COLOR_F {
            r: 0.77,
            g: 0.17,
            b: 0.11,
            a: 1.0,
        };
        let pill_bg = D2D1_COLOR_F {
            r: 0.08,
            g: 0.08,
            b: 0.08,
            a: 0.84,
        };

        let full_rect = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: size_px.width as f32,
            bottom: size_px.height as f32,
        };

        // SAFETY: Valid context on owning UI thread.
        let brush = unsafe { context.CreateSolidColorBrush(&params.dim_color, None) }
            .map_err(|e| AppError::win32("CreateSolidColorBrush(overlay)", e))?;

        // Build optional freeform cutout geometry (full desktop minus polygon).
        let freeform_data =
            if params.mode == SelectionMode::Freeform && params.freeform_points.len() >= 2 {
                // SAFETY: Valid D2D factory.
                let outline = unsafe { d2d_factory.CreatePathGeometry() }
                    .map_err(|e| AppError::win32("CreatePathGeometry(outline)", e))?;
                let sink = unsafe { outline.Open() }
                    .map_err(|e| AppError::win32("ID2D1PathGeometry::Open(outline)", e))?;
                let pts: Vec<Vector2> = params
                    .freeform_points
                    .iter()
                    .map(|p| Vector2 {
                        x: p.x as f32,
                        y: p.y as f32,
                    })
                    .collect();
                let closed = pts.len() >= 3;
                unsafe {
                    sink.BeginFigure(
                        pts[0],
                        if closed {
                            D2D1_FIGURE_BEGIN_FILLED
                        } else {
                            D2D1_FIGURE_BEGIN_HOLLOW
                        },
                    );
                    sink.AddLines(&pts[1..]);
                    sink.EndFigure(if closed {
                        D2D1_FIGURE_END_CLOSED
                    } else {
                        D2D1_FIGURE_END_OPEN
                    });
                    sink.Close()
                        .map_err(|e| AppError::win32("ID2D1GeometrySink::Close(outline)", e))?;
                }

                let cutout = if closed {
                    let full_geo = unsafe { d2d_factory.CreateRectangleGeometry(&full_rect) }
                        .map_err(|e| AppError::win32("CreateRectangleGeometry", e))?;
                    let combined = unsafe { d2d_factory.CreatePathGeometry() }
                        .map_err(|e| AppError::win32("CreatePathGeometry(cutout)", e))?;
                    let csink = unsafe { combined.Open() }
                        .map_err(|e| AppError::win32("ID2D1PathGeometry::Open(cutout)", e))?;
                    unsafe {
                        full_geo
                            .CombineWithGeometry(
                                &outline,
                                D2D1_COMBINE_MODE_EXCLUDE,
                                None,
                                D2D1_DEFAULT_FLATTENING_TOLERANCE,
                                &csink,
                            )
                            .map_err(|e| AppError::win32("CombineWithGeometry", e))?;
                        csink
                            .Close()
                            .map_err(|e| AppError::win32("ID2D1GeometrySink::Close(cutout)", e))?;
                    }
                    Some(combined)
                } else {
                    None
                };
                Some((outline, cutout))
            } else {
                None
            };

        self.set_target(Some(target));
        // 1:1 physical-pixel rendering guarantees exact frozen-frame alignment across mixed DPI.
        self.set_dpi(96);

        let end_result = unsafe {
            context.BeginDraw();
            context.SetTransform(&Matrix3x2 {
                m11: surface_px.width as f32 / size_px.width as f32,
                m22: surface_px.height as f32 / size_px.height as f32,
                ..Matrix3x2::identity()
            });
            snapshot.draw(context, None, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR);

            // Dimming overlay with cutout around active selection.
            brush.SetColor(&params.dim_color);
            if let Some((_, Some(cutout))) = &freeform_data {
                context.FillGeometry(cutout, &brush, None);
            } else if let Some(sel) = params.highlight_rect {
                let l = sel.x as f32;
                let t = sel.y as f32;
                let r = (sel.x as u32 + sel.width) as f32;
                let b = (sel.y as u32 + sel.height) as f32;
                let top = D2D_RECT_F {
                    left: 0.0,
                    top: 0.0,
                    right: full_rect.right,
                    bottom: t,
                };
                let bottom = D2D_RECT_F {
                    left: 0.0,
                    top: b,
                    right: full_rect.right,
                    bottom: full_rect.bottom,
                };
                let left = D2D_RECT_F {
                    left: 0.0,
                    top: t,
                    right: l,
                    bottom: b,
                };
                let right = D2D_RECT_F {
                    left: r,
                    top: t,
                    right: full_rect.right,
                    bottom: b,
                };
                context.FillRectangle(&top, &brush);
                context.FillRectangle(&bottom, &brush);
                context.FillRectangle(&left, &brush);
                context.FillRectangle(&right, &brush);
            } else {
                context.FillRectangle(&full_rect, &brush);
            }

            // Selection outline, corner handles, and live dimension badge.
            let stroke_w = (2.0 * scale).max(1.5);
            if let Some((outline, _)) = &freeform_data {
                brush.SetColor(&params.accent_color);
                context.DrawGeometry(outline, &brush, stroke_w, None);
            } else if let Some(sel) = params.highlight_rect {
                let sel_rf = D2D_RECT_F {
                    left: sel.x as f32,
                    top: sel.y as f32,
                    right: (sel.x as u32 + sel.width) as f32,
                    bottom: (sel.y as u32 + sel.height) as f32,
                };
                brush.SetColor(&params.accent_color);
                context.DrawRectangle(&sel_rf, &brush, stroke_w, None);

                if params.show_handles {
                    let hs = 4.0 * scale;
                    let corners = [
                        (sel_rf.left, sel_rf.top),
                        (sel_rf.right, sel_rf.top),
                        (sel_rf.left, sel_rf.bottom),
                        (sel_rf.right, sel_rf.bottom),
                    ];
                    for (cx, cy) in corners {
                        let hr = D2D_RECT_F {
                            left: cx - hs,
                            top: cy - hs,
                            right: cx + hs,
                            bottom: cy + hs,
                        };
                        brush.SetColor(&white);
                        context.FillRectangle(&hr, &brush);
                        brush.SetColor(&params.accent_color);
                        context.DrawRectangle(&hr, &brush, 1.0, None);
                    }
                }

                // Dimension readout badge.
                let label = format!("{} × {} px", sel.width, sel.height);
                let lw: Vec<u16> = label.encode_utf16().collect();
                let bw = 112.0 * scale;
                let bh = 26.0 * scale;
                let bx = sel_rf
                    .left
                    .clamp(8.0, (full_rect.right - bw - 8.0).max(8.0));
                let by = if sel_rf.top >= bh + 12.0 {
                    sel_rf.top - bh - 6.0
                } else {
                    (sel_rf.bottom + 6.0).min((full_rect.bottom - bh - 8.0).max(8.0))
                };
                let badge = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bx,
                        top: by,
                        right: bx + bw,
                        bottom: by + bh,
                    },
                    radiusX: 4.0 * scale,
                    radiusY: 4.0 * scale,
                };
                brush.SetColor(&pill_bg);
                context.FillRoundedRectangle(&badge, &brush);
                brush.SetColor(&white);
                context.DrawText(
                    &lw,
                    &label_format,
                    &badge.rect,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // Floating DPI-scaled mode toolbar.
            let bar = params.toolbar.bar_rect;
            let bar_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bar.x as f32,
                    top: bar.y as f32,
                    right: (bar.x as u32 + bar.width) as f32,
                    bottom: (bar.y as u32 + bar.height) as f32,
                },
                radiusX: 8.0 * scale,
                radiusY: 8.0 * scale,
            };
            brush.SetColor(&toolbar_bg);
            context.FillRoundedRectangle(&bar_rr, &brush);
            brush.SetColor(&toolbar_border);
            context.DrawRoundedRectangle(&bar_rr, &brush, 1.0, None);

            for &(btn, br) in &params.toolbar.button_rects {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: br.x as f32,
                        top: br.y as f32,
                        right: (br.x as u32 + br.width) as f32,
                        bottom: (br.y as u32 + br.height) as f32,
                    },
                    radiusX: 5.0 * scale,
                    radiusY: 5.0 * scale,
                };
                let is_active = btn.mode() == Some(params.mode);
                let is_hover = params.hovered_button == Some(btn);
                if is_active {
                    brush.SetColor(&btn_active);
                    context.FillRoundedRectangle(&rr, &brush);
                } else if is_hover {
                    brush.SetColor(if btn == ToolbarButton::Cancel {
                        &cancel_hover
                    } else {
                        &btn_hover
                    });
                    context.FillRoundedRectangle(&rr, &brush);
                }
                let text_w: Vec<u16> = btn.label().encode_utf16().collect();
                brush.SetColor(&white);
                context.DrawText(
                    &text_w,
                    &label_format,
                    &rr.rect,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // Hint strip below toolbar.
            let hint_w: Vec<u16> = params.mode.hint().encode_utf16().collect();
            let hint_bw = 390.0 * scale;
            let hint_bh = 26.0 * scale;
            let mon_cx = params.active_monitor_local.x as f32
                + params.active_monitor_local.width as f32 * 0.5;
            let hint_rect = D2D_RECT_F {
                left: mon_cx - hint_bw * 0.5,
                top: bar_rr.rect.bottom + 8.0 * scale,
                right: mon_cx + hint_bw * 0.5,
                bottom: bar_rr.rect.bottom + 8.0 * scale + hint_bh,
            };
            let hint_rr = D2D1_ROUNDED_RECT {
                rect: hint_rect,
                radiusX: 5.0 * scale,
                radiusY: 5.0 * scale,
            };
            brush.SetColor(&pill_bg);
            context.FillRoundedRectangle(&hint_rr, &brush);
            brush.SetColor(&white);
            context.DrawText(
                &hint_w,
                &label_format,
                &hint_rect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );

            context.SetTransform(&Matrix3x2::identity());
            context.EndDraw(None, None)
        };

        self.set_target(None);
        end_result.map_err(|e| AppError::win32("ID2D1DeviceContext::EndDraw(overlay)", e))
    }

    /// Explicitly releases Direct2D and DirectWrite interfaces in reverse dependency order.
    pub fn shutdown(mut self) {
        self.release_resources();
    }

    fn release_resources(&mut self) {
        self.title_gradient.take();
        self.heading_format.take();
        if self.title_format.take().is_some() {
            log_debug!("DirectWrite title text format released");
        }
        if self.status_format.take().is_some() {
            log_debug!("DirectWrite text format released");
        }
        if let Some(context) = self.d2d_context.take() {
            // SAFETY: Detach any bound target before releasing the context.
            unsafe { context.SetTarget(None) };
            drop(context);
            log_debug!("Direct2D device context released");
        }
        if self.d2d_device.take().is_some() {
            log_debug!("Direct2D device released");
        }
        if self.d2d_factory.take().is_some() {
            log_debug!("Direct2D factory released");
        }
        if self.dwrite_factory.take().is_some() {
            log_debug!("DirectWrite factory released");
        }
    }
}

impl Drop for RenderContext {
    fn drop(&mut self) {
        self.release_resources();
    }
}

/// Returns `true` when `err` indicates Direct2D requires recreating the target/device.
pub fn is_recreate_target_error(err: &AppError) -> bool {
    err.hresult() == Some(D2DERR_RECREATE_TARGET)
}

fn effective_dpi_f32(dpi: u32) -> f32 {
    if dpi == 0 { 96.0 } else { dpi as f32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_d2d_recreate_target_error() {
        let err = AppError::win32(
            "EndDraw",
            windows::core::Error::from_hresult(D2DERR_RECREATE_TARGET),
        );
        assert!(is_recreate_target_error(&err));

        let other = AppError::message("EndDraw", "unrelated");
        assert!(!is_recreate_target_error(&other));
    }

    #[test]
    fn clamps_zero_dpi_to_96() {
        assert!((effective_dpi_f32(0) - 96.0).abs() < f32::EPSILON);
        assert!((effective_dpi_f32(120) - 120.0).abs() < f32::EPSILON);
    }
}
