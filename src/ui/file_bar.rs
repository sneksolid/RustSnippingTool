//! Shared layout for the file and settings controls.
use super::RectDip;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    New,
    Save,
    SaveAs,
    Copy,
    Settings,
}

pub fn buttons(editor: bool) -> Vec<(Action, &'static str, RectDip)> {
    let top = if editor { 120.0 } else { 40.0 };
    let items: &[(Action, &str, f32)] = if editor {
        &[
            (Action::New, "New snip", 82.0),
            (Action::Save, "Save", 60.0),
            (Action::SaveAs, "Save As", 76.0),
            (Action::Copy, "Copy", 60.0),
            (Action::Settings, "Settings", 78.0),
        ]
    } else {
        &[
            (Action::New, "New snip", 82.0),
            (Action::Settings, "Settings", 78.0),
        ]
    };
    let mut x = 10.0;
    items
        .iter()
        .map(|&(action, label, width)| {
            let rect = RectDip::new(x, top, x + width, top + 32.0);
            x += width + 6.0;
            (action, label, rect)
        })
        .collect()
}

pub fn hit(editor: bool, x: f32, y: f32) -> Option<Action> {
    buttons(editor)
        .into_iter()
        .find(|(_, _, r)| r.contains(x, y))
        .map(|(a, _, _)| a)
}
