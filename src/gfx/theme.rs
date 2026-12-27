//! Dark theme palette inspired by Windows 11 Snipping Tool (minimal, no theme engine).

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

pub(crate) const fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

/// Colors for the application window shell and chrome controls.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub window_bg: D2D1_COLOR_F,
    pub titlebar_bg: D2D1_COLOR_F,
    pub titlebar_inactive_bg: D2D1_COLOR_F,
    pub titlebar_divider: D2D1_COLOR_F,
    pub text_primary: D2D1_COLOR_F,
    pub text_secondary: D2D1_COLOR_F,
    pub text_inactive: D2D1_COLOR_F,
    pub caption_hover_bg: D2D1_COLOR_F,
    pub caption_pressed_bg: D2D1_COLOR_F,
    pub close_hover_bg: D2D1_COLOR_F,
    pub close_pressed_bg: D2D1_COLOR_F,
    pub close_hover_fg: D2D1_COLOR_F,
    pub focus_ring: D2D1_COLOR_F,
    pub accent: D2D1_COLOR_F,
}

impl Theme {
    /// Initial dark theme matching the Windows 11 Snipping Tool aesthetic on Windows 10.
    pub const fn dark() -> Self {
        Self {
            window_bg: rgba(0x19, 0x1D, 0x25, 1.0),
            titlebar_bg: rgba(0x25, 0x2B, 0x36, 1.0),
            titlebar_inactive_bg: rgba(0x22, 0x26, 0x2E, 1.0),
            titlebar_divider: rgba(0xFF, 0xFF, 0xFF, 0.08),
            text_primary: rgba(0xF2, 0xF2, 0xF2, 1.0),
            text_secondary: rgba(0xB8, 0xB8, 0xB8, 1.0),
            text_inactive: rgba(0xA0, 0xA0, 0xA0, 1.0),
            caption_hover_bg: rgba(0xFF, 0xFF, 0xFF, 0.09),
            caption_pressed_bg: rgba(0xFF, 0xFF, 0xFF, 0.05),
            close_hover_bg: rgba(0xC4, 0x2B, 0x1C, 1.0),
            close_pressed_bg: rgba(0xB0, 0x25, 0x18, 1.0),
            close_hover_fg: rgba(0xFF, 0xFF, 0xFF, 1.0),
            focus_ring: rgba(0x60, 0xCD, 0xFF, 1.0),
            accent: rgba(0x00, 0x78, 0xD4, 1.0),
        }
    }
}
