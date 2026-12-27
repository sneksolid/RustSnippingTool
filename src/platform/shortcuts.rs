//! Native Save As dialog and global capture shortcuts.
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetSaveFileNameW, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};
use windows::core::{PCWSTR, PWSTR};

use crate::error::{AppError, Result};
use crate::overlay::SelectionMode;
use crate::settings::HotkeyBinding;

pub fn save_as(hwnd: HWND, folder: &Path, suggested_name: &str) -> Result<Option<PathBuf>> {
    let mut file = vec![0u16; 32768];
    let name: Vec<u16> = suggested_name.encode_utf16().collect();
    if name.len() >= file.len() {
        return Err(AppError::message(
            "Save As",
            "suggested filename is too long",
        ));
    }
    file[..name.len()].copy_from_slice(&name);
    let initial: Vec<u16> = folder.as_os_str().encode_wide().chain(Some(0)).collect();
    let filter: Vec<u16> = "PNG image\0*.png\0\0".encode_utf16().collect();
    let ext: Vec<u16> = "png\0".encode_utf16().collect();
    let title: Vec<u16> = "Save screenshot as".encode_utf16().chain(Some(0)).collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrInitialDir: PCWSTR(initial.as_ptr()),
        lpstrTitle: PCWSTR(title.as_ptr()),
        lpstrDefExt: PCWSTR(ext.as_ptr()),
        Flags: OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    // SAFETY: All dialog buffers remain valid and writable for the duration of the modal call.
    unsafe {
        if !GetSaveFileNameW(&mut dialog).as_bool() {
            let code = CommDlgExtendedError().0;
            return if code == 0 {
                Ok(None)
            } else {
                Err(AppError::message(
                    "Save As dialog",
                    format!("error {code:#x}"),
                ))
            };
        }
    }
    let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    let path = PathBuf::from(String::from_utf16_lossy(&file[..end]));
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    {
        return Err(AppError::message("Save As", "choose a .png filename"));
    }
    Ok(Some(path))
}

const ACTIONS: [(i32, SelectionMode, &str); 4] = [
    (101, SelectionMode::Rectangular, "Rectangle"),
    (102, SelectionMode::Freeform, "Freeform"),
    (103, SelectionMode::Window, "Window"),
    (104, SelectionMode::Fullscreen, "Fullscreen"),
];

pub fn hotkey_mode(id: i32) -> Option<SelectionMode> {
    ACTIONS
        .iter()
        .find(|(key, _, _)| *key == id)
        .map(|(_, mode, _)| *mode)
}

pub fn describe(bindings: &[HotkeyBinding; 4]) -> String {
    ACTIONS
        .iter()
        .zip(bindings)
        .map(|((_, _, action), binding)| format!("{action}: {}", format_binding(*binding)))
        .collect::<Vec<_>>()
        .join("  |  ")
}

pub fn format_binding(binding: HotkeyBinding) -> String {
    let mut parts = Vec::with_capacity(5);
    if binding.modifiers & 1 != 0 {
        parts.push("Ctrl".to_owned());
    }
    if binding.modifiers & 2 != 0 {
        parts.push("Shift".to_owned());
    }
    if binding.modifiers & 4 != 0 {
        parts.push("Alt".to_owned());
    }
    if binding.modifiers & 8 != 0 {
        parts.push("Win".to_owned());
    }
    parts.push(key_name(binding.key));
    parts.join("+")
}

fn key_name(key: u16) -> String {
    match key {
        0x70..=0x87 => format!("F{}", key - 0x6F),
        0x41..=0x5A | 0x30..=0x39 => char::from_u32(u32::from(key)).unwrap_or('?').to_string(),
        0x2C => "Print Screen".into(),
        0x20 => "Space".into(),
        0x1B => "Esc".into(),
        0x09 => "Tab".into(),
        _ => format!("VK {key:#04X}"),
    }
}

pub struct Hotkeys {
    hwnd: HWND,
    registered: Vec<i32>,
}
impl Hotkeys {
    pub fn register(hwnd: HWND, bindings: &[HotkeyBinding; 4]) -> (Self, Vec<String>) {
        let mut hotkeys = Self {
            hwnd,
            registered: Vec::new(),
        };
        let errors = hotkeys.apply(bindings);
        (hotkeys, errors)
    }

    pub fn apply(&mut self, bindings: &[HotkeyBinding; 4]) -> Vec<String> {
        self.unregister_all();
        let mut errors = Vec::new();
        for ((id, _, label), binding) in ACTIONS.into_iter().zip(bindings) {
            let mut modifiers: HOT_KEY_MODIFIERS = MOD_NOREPEAT;
            if binding.modifiers & 1 != 0 {
                modifiers |= MOD_CONTROL;
            }
            if binding.modifiers & 2 != 0 {
                modifiers |= MOD_SHIFT;
            }
            if binding.modifiers & 4 != 0 {
                modifiers |= MOD_ALT;
            }
            if binding.modifiers & 8 != 0 {
                modifiers |= MOD_WIN;
            }
            // SAFETY: Registration is owned by this live hidden/editor window and released on drop.
            match unsafe { RegisterHotKey(Some(self.hwnd), id, modifiers, u32::from(binding.key)) }
            {
                Ok(()) => self.registered.push(id),
                Err(e) => errors.push(format!("{label}: {e}")),
            }
        }
        errors
    }

    fn unregister_all(&mut self) {
        for id in self.registered.drain(..) {
            // SAFETY: Unregister only hotkeys successfully registered by this object.
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), id);
            }
        }
    }
}
impl Drop for Hotkeys {
    fn drop(&mut self) {
        self.unregister_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_modifiers_and_special_keys() {
        assert_eq!(
            format_binding(HotkeyBinding {
                modifiers: 7,
                key: 0x2C
            }),
            "Ctrl+Shift+Alt+Print Screen"
        );
        assert_eq!(
            format_binding(HotkeyBinding {
                modifiers: 0,
                key: 0x7B
            }),
            "F12"
        );
    }

    #[test]
    fn action_ids_retain_all_capture_modes() {
        assert_eq!(hotkey_mode(101), Some(SelectionMode::Rectangular));
        assert_eq!(hotkey_mode(102), Some(SelectionMode::Freeform));
        assert_eq!(hotkey_mode(103), Some(SelectionMode::Window));
        assert_eq!(hotkey_mode(104), Some(SelectionMode::Fullscreen));
        assert_eq!(hotkey_mode(105), None);
    }
}
