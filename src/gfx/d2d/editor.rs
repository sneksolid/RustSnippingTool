//! Direct2D editor rendering. The source bitmap and vector strokes remain independent.

use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_SOLID, D2D1_ELLIPSE,
    D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LINE_JOIN_ROUND, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, ID2D1Bitmap1, ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL;

use super::{D2D1_DRAW_TEXT_OPTIONS_NONE, RenderContext};
use crate::editor::{BoxF, COLORS, Command, Editor, Point, controls};
use crate::error::{AppError, Result};
use crate::gfx::theme::Theme;
use crate::platform::dpi::SizePx;
use crate::ui::WindowChrome;

fn rect(r: BoxF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn color(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

fn vector(p: Point) -> Vector2 {
    Vector2 { x: p.x, y: p.y }
}

impl RenderContext {
    pub fn draw_editor_target(
        &self,
        target: &ID2D1Bitmap1,
        surface: (SizePx, u32),
        theme: &Theme,
        chrome: &WindowChrome,
        editor: &Editor,
        bitmap: &crate::gfx::GpuBitmap,
    ) -> Result<()> {
        let (size, dpi) = surface;
        self.draw_shell_target(target, size, dpi, theme, chrome, "")?;
        let ctx = self
            .d2d_context
            .as_ref()
            .ok_or_else(|| AppError::message("editor", "missing D2D context"))?;
        let factory = self
            .d2d_factory
            .as_ref()
            .ok_or_else(|| AppError::message("editor", "missing D2D factory"))?;
        let format = self
            .status_format
            .as_ref()
            .ok_or_else(|| AppError::message("editor", "missing text format"))?;
        let scale = dpi.max(1) as f32 / 96.0;
        let (w, h) = (size.width as f32 / scale, size.height as f32 / scale);
        let view = editor.view(w, h);
        let state = &editor.doc.state;
        let crop = state.crop;
        let a = view.source_to_screen(state, Point::new(0.0, 0.0));
        let b = view.source_to_screen(state, Point::new(1.0, 0.0));
        let c = view.source_to_screen(state, Point::new(0.0, 1.0));
        let transform = Matrix3x2 {
            m11: b.x - a.x,
            m12: b.y - a.y,
            m21: c.x - a.x,
            m22: c.y - a.y,
            m31: a.x,
            m32: a.y,
        };
        let clip = D2D_RECT_F {
            left: view.canvas.left.max(view.image.left),
            top: view.canvas.top.max(view.image.top),
            right: view.canvas.right.min(view.image.right),
            bottom: view.canvas.bottom.min(view.image.bottom),
        };
        let brush = unsafe { ctx.CreateSolidColorBrush(&color(255, 255, 255, 1.0), None) }
            .map_err(|e| AppError::win32("CreateSolidColorBrush(editor)", e))?;
        let style = unsafe {
            ID2D1Factory::CreateStrokeStyle(
                factory,
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )
        }
        .map_err(|e| AppError::win32("CreateStrokeStyle(editor)", e))?;
        let mut paths = Vec::new();
        for stroke in state
            .strokes
            .iter()
            .map(|s| s.as_ref())
            .chain(editor.pending.iter())
        {
            if stroke.points.len() < 2 {
                paths.push((stroke, None));
                continue;
            }
            let path = unsafe { factory.CreatePathGeometry() }
                .map_err(|e| AppError::win32("CreatePathGeometry(stroke)", e))?;
            let sink = unsafe { path.Open() }.map_err(|e| AppError::win32("Open(stroke)", e))?;
            let points: Vec<_> = stroke.points.iter().copied().map(vector).collect();
            unsafe {
                sink.BeginFigure(points[0], D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddLines(&points[1..]);
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                sink.Close()
            }
            .map_err(|e| AppError::win32("Close(stroke)", e))?;
            paths.push((stroke, Some(path)));
        }
        let buttons = controls();
        let footer = if !editor.status.is_empty() {
            editor.status.clone()
        } else {
            format!(
                "{} × {} px     |     {:.0}%     |     Width {:.0} px     |     Right-drag to pan     |     N New snip",
                state.dimensions().0,
                state.dimensions().1,
                view.scale * scale * 100.0,
                editor.width
            )
        };
        let footer_wide: Vec<u16> = footer.encode_utf16().collect();
        self.set_target(Some(target));
        self.set_dpi(dpi);
        // SAFETY: All D2D resources belong to this UI thread. Clips and transforms are balanced
        // before EndDraw, including when EndDraw reports device loss.
        let result = unsafe {
            ctx.BeginDraw();
            ctx.SetTransform(&Matrix3x2::identity());
            brush.SetColor(&color(32, 32, 32, 1.0));
            ctx.FillRectangle(
                &D2D_RECT_F {
                    left: 0.0,
                    top: 32.0,
                    right: w,
                    bottom: h,
                },
                &brush,
            );
            brush.SetColor(&color(24, 24, 24, 1.0));
            ctx.FillRectangle(&rect(view.canvas), &brush);
            ctx.PushAxisAlignedClip(&rect(view.canvas), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            if clip.right > clip.left && clip.bottom > clip.top {
                ctx.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                ctx.SetTransform(&transform);
                bitmap.draw(ctx, Some(crop), D2D1_INTERPOLATION_MODE_LINEAR);
                for (stroke, path) in &paths {
                    let (r, g, b) = COLORS[stroke.color];
                    brush.SetColor(&color(r, g, b, if stroke.highlighter { 0.38 } else { 1.0 }));
                    if let Some(path) = path {
                        ctx.DrawGeometry(path, &brush, stroke.width, &style);
                    } else if let Some(p) = stroke.points.first() {
                        ctx.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: vector(*p),
                                radiusX: stroke.width / 2.0,
                                radiusY: stroke.width / 2.0,
                            },
                            &brush,
                        );
                    }
                }
                ctx.SetTransform(&Matrix3x2::identity());
                ctx.PopAxisAlignedClip();
            }
            if let Some((a, b)) = editor.crop_preview {
                let a = view.source_to_screen(state, a);
                let b = view.source_to_screen(state, b);
                brush.SetColor(&color(96, 205, 255, 1.0));
                ctx.DrawRectangle(
                    &D2D_RECT_F {
                        left: a.x.min(b.x),
                        top: a.y.min(b.y),
                        right: a.x.max(b.x),
                        bottom: a.y.max(b.y),
                    },
                    &brush,
                    2.0,
                    None,
                );
            }
            ctx.PopAxisAlignedClip();
            for (cmd, label, bounds) in buttons {
                let selected = matches!(cmd, Command::Tool(t) if t == editor.tool);
                let disabled = (cmd == Command::Undo && !editor.doc.can_undo())
                    || (cmd == Command::Redo && !editor.doc.can_redo());
                let rr = D2D1_ROUNDED_RECT {
                    rect: rect(bounds),
                    radiusX: 7.0,
                    radiusY: 7.0,
                };
                let hover = chrome.pointer().is_some_and(|(x, y)| {
                    x >= bounds.left && x < bounds.right && y >= bounds.top && y < bounds.bottom
                });
                brush.SetColor(&color(
                    if selected {
                        17
                    } else if hover {
                        67
                    } else {
                        45
                    },
                    if selected {
                        105
                    } else if hover {
                        77
                    } else {
                        53
                    },
                    if selected {
                        180
                    } else if hover {
                        91
                    } else {
                        65
                    },
                    1.0,
                ));
                ctx.FillRoundedRectangle(&rr, &brush);
                brush.SetColor(&color(180, 205, 235, 0.18));
                ctx.DrawRoundedRectangle(&rr, &brush, 1.0, None);
                if let Command::Color(i) = cmd {
                    let (r, g, b) = COLORS[i];
                    let cx = (bounds.left + bounds.right) / 2.0;
                    let cy = (bounds.top + bounds.bottom) / 2.0;
                    brush.SetColor(&color(r, g, b, 1.0));
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2 { x: cx, y: cy },
                            radiusX: 9.0,
                            radiusY: 9.0,
                        },
                        &brush,
                    );
                    if i == editor.color {
                        brush.SetColor(&color(255, 255, 255, 1.0));
                        ctx.DrawEllipse(
                            &D2D1_ELLIPSE {
                                point: Vector2 { x: cx, y: cy },
                                radiusX: 11.0,
                                radiusY: 11.0,
                            },
                            &brush,
                            1.5,
                            None,
                        );
                    }
                } else {
                    brush.SetColor(&color(
                        if disabled { 130 } else { 245 },
                        if disabled { 130 } else { 245 },
                        if disabled { 130 } else { 245 },
                        1.0,
                    ));
                    let wide: Vec<u16> = label.encode_utf16().collect();
                    ctx.DrawText(
                        &wide,
                        format,
                        &rect(bounds),
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
            brush.SetColor(&color(210, 210, 210, 1.0));
            for (label, left, right) in [("Width", 188.0, 232.0), ("Zoom", 302.0, 340.0)] {
                let wide: Vec<u16> = label.encode_utf16().collect();
                ctx.DrawText(
                    &wide,
                    format,
                    &D2D_RECT_F {
                        left,
                        top: 80.0,
                        right,
                        bottom: 112.0,
                    },
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            super::draw_file_bar(ctx, &brush, format, true, chrome);
            brush.SetColor(&color(210, 210, 210, 1.0));
            ctx.DrawText(
                &footer_wide,
                format,
                &D2D_RECT_F {
                    left: 0.0,
                    top: h - 26.0,
                    right: w,
                    bottom: h,
                },
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            ctx.EndDraw(None, None)
        };
        self.set_target(None);
        result.map_err(|e| AppError::win32("EndDraw(editor)", e))
    }
}
