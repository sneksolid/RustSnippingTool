//! Minimal, app-specific window chrome layout, hit-testing, and keyboard navigation state.

/// Height of the custom title bar in DIPs.
pub const TITLE_BAR_HEIGHT_DIP: f32 = 32.0;
/// Width of each caption button (minimize, maximize/restore, close) in DIPs.
pub const CAPTION_BUTTON_WIDTH_DIP: f32 = 46.0;
/// Interactive outer resize handle thickness in DIPs when the window is not maximized.
pub const RESIZE_BORDER_DIP: f32 = 6.0;

/// DIP-space rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectDip {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectDip {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn width(self) -> f32 {
        (self.right - self.left).max(0.0)
    }

    pub fn height(self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }
}

/// Focusable controls inside the custom title bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleBarControl {
    Minimize,
    MaximizeRestore,
    Close,
}

impl TitleBarControl {
    const ORDER: [Self; 3] = [Self::Minimize, Self::MaximizeRestore, Self::Close];

    fn step(self, delta: isize) -> Self {
        let idx = Self::ORDER.iter().position(|&c| c == self).unwrap_or(0) as isize;
        let len = Self::ORDER.len() as isize;
        let next = (idx + delta).rem_euclid(len) as usize;
        Self::ORDER[next]
    }
}

/// Client-area hit-test zone returned to `WM_NCHITTEST`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitZone {
    CaptionButton(TitleBarControl),
    Caption,
    Client,
}

/// Action requested by clicking or activating a title-bar control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeAction {
    None,
    Minimize,
    ToggleMaximize,
    Close,
}

impl ChromeAction {
    fn from_control(ctrl: TitleBarControl) -> Self {
        match ctrl {
            TitleBarControl::Minimize => Self::Minimize,
            TitleBarControl::MaximizeRestore => Self::ToggleMaximize,
            TitleBarControl::Close => Self::Close,
        }
    }
}

/// State and geometry for the custom title bar and its native window controls.
#[derive(Debug, Clone)]
pub struct WindowChrome {
    width_dip: f32,
    height_dip: f32,
    maximized: bool,
    active: bool,
    hovered: Option<TitleBarControl>,
    pressed: Option<TitleBarControl>,
    focused: Option<TitleBarControl>,
    focus_visible: bool,
    pointer: Option<(f32, f32)>,
    body_pressed: bool,
}

impl Default for WindowChrome {
    fn default() -> Self {
        Self::new(720.0, 440.0)
    }
}

impl WindowChrome {
    pub fn new(width_dip: f32, height_dip: f32) -> Self {
        Self {
            width_dip: width_dip.max(0.0),
            height_dip: height_dip.max(0.0),
            maximized: false,
            active: true,
            hovered: None,
            pressed: None,
            focused: None,
            focus_visible: false,
            pointer: None,
            body_pressed: false,
        }
    }

    pub fn width_dip(&self) -> f32 {
        self.width_dip
    }

    pub fn height_dip(&self) -> f32 {
        self.height_dip
    }

    pub fn is_maximized(&self) -> bool {
        self.maximized
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn pointer(&self) -> Option<(f32, f32)> {
        self.pointer
    }
    pub fn body_pressed(&self) -> bool {
        self.body_pressed
    }

    pub fn hovered(&self) -> Option<TitleBarControl> {
        self.hovered
    }

    pub fn pressed(&self) -> Option<TitleBarControl> {
        self.pressed
    }

    pub fn focused_visible(&self) -> Option<TitleBarControl> {
        if self.focus_visible {
            self.focused
        } else {
            None
        }
    }

    pub fn set_size_dip(&mut self, width_dip: f32, height_dip: f32) {
        self.width_dip = width_dip.max(0.0);
        self.height_dip = height_dip.max(0.0);
    }

    pub fn set_maximized(&mut self, maximized: bool) -> bool {
        if self.maximized == maximized {
            return false;
        }
        self.maximized = maximized;
        true
    }

    pub fn set_active(&mut self, active: bool) -> bool {
        let mut changed = self.active != active;
        self.active = active;
        if !active {
            if self.hovered.take().is_some() {
                changed = true;
            }
            if self.pressed.take().is_some() {
                changed = true;
            }
        }
        changed
    }

    pub fn title_bar_rect(&self) -> RectDip {
        RectDip::new(0.0, 0.0, self.width_dip, TITLE_BAR_HEIGHT_DIP)
    }

    pub fn button_rect(&self, control: TitleBarControl) -> RectDip {
        let right = self.width_dip;
        let w = CAPTION_BUTTON_WIDTH_DIP;
        match control {
            TitleBarControl::Close => RectDip::new(right - w, 0.0, right, TITLE_BAR_HEIGHT_DIP),
            TitleBarControl::MaximizeRestore => {
                RectDip::new(right - w * 2.0, 0.0, right - w, TITLE_BAR_HEIGHT_DIP)
            }
            TitleBarControl::Minimize => {
                RectDip::new(right - w * 3.0, 0.0, right - w * 2.0, TITLE_BAR_HEIGHT_DIP)
            }
        }
    }

    pub fn hit_test(&self, x_dip: f32, y_dip: f32) -> HitZone {
        if y_dip < 0.0 || y_dip >= TITLE_BAR_HEIGHT_DIP || x_dip < 0.0 || x_dip >= self.width_dip {
            return HitZone::Client;
        }
        for &ctrl in &TitleBarControl::ORDER {
            if self.button_rect(ctrl).contains(x_dip, y_dip) {
                return HitZone::CaptionButton(ctrl);
            }
        }
        HitZone::Caption
    }

    /// Updates hover state on pointer movement; returns `true` if a repaint is needed.
    pub fn on_mouse_move(&mut self, x_dip: f32, y_dip: f32) -> bool {
        let old_toolbar = self
            .pointer
            .is_some_and(|(_, y)| (36.0..156.0).contains(&y));
        let new_toolbar = (36.0..156.0).contains(&y_dip);
        let toolbar_changed = (old_toolbar || new_toolbar) && self.pointer != Some((x_dip, y_dip));
        self.pointer = Some((x_dip, y_dip));
        let next = match self.hit_test(x_dip, y_dip) {
            HitZone::CaptionButton(ctrl) => Some(ctrl),
            HitZone::Caption | HitZone::Client => None,
        };
        if self.hovered != next {
            self.hovered = next;
            true
        } else {
            toolbar_changed
        }
    }

    /// Clears hover state when pointer leaves the window; returns `true` if changed.
    pub fn on_mouse_leave(&mut self) -> bool {
        let toolbar = self
            .pointer
            .take()
            .is_some_and(|(_, y)| (36.0..156.0).contains(&y));
        self.hovered.take().is_some() || toolbar
    }

    /// Records press on a caption button; returns `(needs_repaint, should_capture)`.
    pub fn on_mouse_down(&mut self, x_dip: f32, y_dip: f32) -> (bool, bool) {
        self.pointer = Some((x_dip, y_dip));
        self.body_pressed = y_dip >= TITLE_BAR_HEIGHT_DIP;
        let mut dirty = false;
        if self.focus_visible {
            self.focus_visible = false;
            dirty = true;
        }

        let target = match self.hit_test(x_dip, y_dip) {
            HitZone::CaptionButton(ctrl) => Some(ctrl),
            HitZone::Caption | HitZone::Client => None,
        };
        if self.pressed != target {
            self.pressed = target;
            dirty = true;
        }
        if let Some(ctrl) = target {
            self.focused = Some(ctrl);
            return (dirty, true);
        }
        (dirty, false)
    }

    /// Completes a click if released inside the originally pressed button.
    pub fn on_mouse_up(&mut self, x_dip: f32, y_dip: f32) -> (bool, ChromeAction) {
        self.pointer = Some((x_dip, y_dip));
        let body_dirty = std::mem::take(&mut self.body_pressed);
        let Some(pressed) = self.pressed.take() else {
            return (body_dirty, ChromeAction::None);
        };
        let released = match self.hit_test(x_dip, y_dip) {
            HitZone::CaptionButton(ctrl) => Some(ctrl),
            HitZone::Caption | HitZone::Client => None,
        };
        self.hovered = released;
        let action = if released == Some(pressed) {
            ChromeAction::from_control(pressed)
        } else {
            ChromeAction::None
        };
        (true, action)
    }

    /// Cancels an active button press when mouse capture is lost.
    pub fn on_capture_lost(&mut self) -> bool {
        let body = std::mem::take(&mut self.body_pressed);
        self.pressed.take().is_some() || body
    }

    /// Advances keyboard focus across title-bar controls (`Tab` / `Shift+Tab`).
    pub fn on_tab(&mut self, reverse: bool) -> bool {
        let next = match self.focused {
            Some(ctrl) if self.focus_visible => ctrl.step(if reverse { -1 } else { 1 }),
            _ if reverse => TitleBarControl::Close,
            _ => TitleBarControl::Minimize,
        };
        self.focused = Some(next);
        self.focus_visible = true;
        true
    }

    /// Moves focus left or right when keyboard focus is active.
    pub fn on_arrow_x(&mut self, delta: isize) -> bool {
        if !self.focus_visible {
            return self.on_tab(delta < 0);
        }
        let next = self
            .focused
            .unwrap_or(TitleBarControl::Minimize)
            .step(delta);
        self.focused = Some(next);
        true
    }

    /// Activates the currently focused title-bar control (`Enter` / `Space`).
    pub fn on_activate_focused(&mut self) -> ChromeAction {
        if !self.focus_visible {
            return ChromeAction::None;
        }
        match self.focused {
            Some(ctrl) => ChromeAction::from_control(ctrl),
            None => ChromeAction::None,
        }
    }

    /// Clears the visible keyboard focus indicator (`Escape`).
    pub fn on_escape(&mut self) -> bool {
        if self.focus_visible {
            self.focus_visible = false;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_tests_title_bar_and_caption_buttons() {
        let chrome = WindowChrome::new(720.0, 440.0);
        assert_eq!(chrome.hit_test(100.0, 16.0), HitZone::Caption);
        assert_eq!(chrome.hit_test(100.0, 40.0), HitZone::Client);
        assert_eq!(
            chrome.hit_test(700.0, 16.0),
            HitZone::CaptionButton(TitleBarControl::Close)
        );
        assert_eq!(
            chrome.hit_test(650.0, 16.0),
            HitZone::CaptionButton(TitleBarControl::MaximizeRestore)
        );
        assert_eq!(
            chrome.hit_test(600.0, 16.0),
            HitZone::CaptionButton(TitleBarControl::Minimize)
        );
    }

    #[test]
    fn click_fires_only_on_matching_press_and_release() {
        let mut chrome = WindowChrome::new(720.0, 440.0);
        let (dirty, capture) = chrome.on_mouse_down(700.0, 16.0);
        assert!(dirty && capture);
        assert_eq!(chrome.pressed(), Some(TitleBarControl::Close));

        // Release outside button cancels click.
        let (_, action) = chrome.on_mouse_up(100.0, 100.0);
        assert_eq!(action, ChromeAction::None);

        // Matching press + release emits action.
        chrome.on_mouse_down(600.0, 16.0);
        let (_, action) = chrome.on_mouse_up(605.0, 12.0);
        assert_eq!(action, ChromeAction::Minimize);
    }

    #[test]
    fn keyboard_navigation_cycles_and_activates() {
        let mut chrome = WindowChrome::new(720.0, 440.0);
        assert_eq!(chrome.focused_visible(), None);

        chrome.on_tab(false);
        assert_eq!(chrome.focused_visible(), Some(TitleBarControl::Minimize));
        chrome.on_tab(false);
        assert_eq!(
            chrome.focused_visible(),
            Some(TitleBarControl::MaximizeRestore)
        );
        chrome.on_tab(false);
        assert_eq!(chrome.focused_visible(), Some(TitleBarControl::Close));
        chrome.on_tab(false);
        assert_eq!(chrome.focused_visible(), Some(TitleBarControl::Minimize));

        chrome.on_tab(true);
        assert_eq!(chrome.focused_visible(), Some(TitleBarControl::Close));
        assert_eq!(chrome.on_activate_focused(), ChromeAction::Close);

        chrome.on_arrow_x(-1);
        assert_eq!(
            chrome.focused_visible(),
            Some(TitleBarControl::MaximizeRestore)
        );
        assert_eq!(chrome.on_activate_focused(), ChromeAction::ToggleMaximize);

        assert!(chrome.on_escape());
        assert_eq!(chrome.focused_visible(), None);
        assert_eq!(chrome.on_activate_focused(), ChromeAction::None);
    }
}
pub mod file_bar;
