//! Per-user screenshot destination and native folder selection.
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::{env, fs};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    FOLDERID_Pictures, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
    IShellItem, SHCreateItemFromParsingName, SHGetKnownFolderPath, SIGDN_FILESYSPATH,
};
use windows::core::PCWSTR;

use crate::error::{AppError, Result};

const SETTINGS_VERSION: &str = "version=2";
const SETTINGS_VERSION_3: &str = "version=3";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavePolicy {
    Automatic,
    Ask,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotkeyBinding {
    /// Ctrl=1, Shift=2, Alt=4 and Windows=8.
    pub modifiers: u8,
    pub key: u16,
}

pub const DEFAULT_HOTKEYS: [HotkeyBinding; 4] = [
    HotkeyBinding {
        modifiers: 3,
        key: 0x78,
    }, // Ctrl+Shift+F9: rectangle
    HotkeyBinding {
        modifiers: 3,
        key: 0x77,
    }, // Ctrl+Shift+F8: freeform
    HotkeyBinding {
        modifiers: 3,
        key: 0x79,
    }, // Ctrl+Shift+F10: window
    HotkeyBinding {
        modifiers: 3,
        key: 0x7A,
    }, // Ctrl+Shift+F11: fullscreen
];

#[derive(Clone, Debug)]
pub struct Settings {
    pub destination: PathBuf,
    pub default_destination: PathBuf,
    pub hotkeys: [HotkeyBinding; 4],
    pub save_policy: SavePolicy,
    pub automatic_clipboard: bool,
    file: PathBuf,
}

fn io_error(context: &'static str, e: std::io::Error) -> AppError {
    AppError::message(context, e.to_string())
}

fn default_destination() -> Result<PathBuf> {
    // SAFETY: The known-folder API allocates a NUL-terminated string with CoTaskMemAlloc.
    unsafe {
        let ptr = SHGetKnownFolderPath(&FOLDERID_Pictures, Default::default(), None)
            .map_err(|e| AppError::win32("Pictures folder", e))?;
        let path = ptr.to_string().map(PathBuf::from);
        CoTaskMemFree(Some(ptr.0.cast()));
        Ok(path
            .map_err(|e| AppError::message("Pictures folder", e.to_string()))?
            .join("Snips"))
    }
}

impl Settings {
    pub fn load() -> Result<Self> {
        let default_destination = default_destination()?;
        let root = env::var_os("LOCALAPPDATA")
            .ok_or_else(|| AppError::message("settings", "LOCALAPPDATA is unavailable"))?;
        let file = PathBuf::from(root)
            .join("NativeSnippingTool")
            .join("settings.txt");
        let (destination, hotkeys, save_policy, automatic_clipboard) =
            match fs::read_to_string(&file) {
                Ok(text)
                    if matches!(
                        text.lines().next(),
                        Some(SETTINGS_VERSION | SETTINGS_VERSION_3)
                    ) =>
                {
                    parse_settings(&text)?
                }
                Ok(text) if !text.trim_end().is_empty() => (
                    PathBuf::from(text.trim_end()),
                    DEFAULT_HOTKEYS,
                    SavePolicy::Automatic,
                    true,
                ),
                Ok(_) => (
                    default_destination.clone(),
                    DEFAULT_HOTKEYS,
                    SavePolicy::Automatic,
                    true,
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (
                    default_destination.clone(),
                    DEFAULT_HOTKEYS,
                    SavePolicy::Automatic,
                    true,
                ),
                Err(e) => return Err(io_error("read settings", e)),
            };
        Ok(Self {
            destination,
            default_destination,
            hotkeys,
            save_policy,
            automatic_clipboard,
            file,
        })
    }

    pub fn set_destination(&mut self, path: &Path) -> Result<()> {
        if !path.is_absolute() || !path.is_dir() {
            return Err(AppError::message(
                "settings",
                "choose an existing absolute folder",
            ));
        }
        self.persist(
            path.to_owned(),
            self.hotkeys,
            self.save_policy,
            self.automatic_clipboard,
        )
    }

    pub fn restore_default(&mut self) -> Result<()> {
        self.persist(
            self.default_destination.clone(),
            self.hotkeys,
            self.save_policy,
            self.automatic_clipboard,
        )
    }

    pub fn set_hotkeys(&mut self, hotkeys: [HotkeyBinding; 4]) -> Result<()> {
        validate_hotkeys(&hotkeys)?;
        self.persist(
            self.destination.clone(),
            hotkeys,
            self.save_policy,
            self.automatic_clipboard,
        )
    }

    pub fn set_workflow(
        &mut self,
        save_policy: SavePolicy,
        automatic_clipboard: bool,
    ) -> Result<()> {
        self.persist(
            self.destination.clone(),
            self.hotkeys,
            save_policy,
            automatic_clipboard,
        )
    }

    fn persist(
        &mut self,
        destination: PathBuf,
        hotkeys: [HotkeyBinding; 4],
        save_policy: SavePolicy,
        automatic_clipboard: bool,
    ) -> Result<()> {
        let path_text = destination
            .to_str()
            .ok_or_else(|| AppError::message("settings", "folder name cannot be stored"))?;
        let parent = self
            .file
            .parent()
            .ok_or_else(|| AppError::message("settings", "invalid settings path"))?;
        fs::create_dir_all(parent).map_err(|e| io_error("create settings folder", e))?;
        let temporary = self
            .file
            .with_extension(format!("{}.tmp", std::process::id()));
        let mut text = format!("{SETTINGS_VERSION_3}\ndestination={path_text}\n");
        for (name, binding) in ["rectangle", "freeform", "window", "fullscreen"]
            .into_iter()
            .zip(hotkeys)
        {
            text.push_str(&format!("{name}={},{}\n", binding.modifiers, binding.key));
        }
        text.push_str(&format!(
            "save_policy={}\nautomatic_clipboard={}\n",
            match save_policy {
                SavePolicy::Automatic => "automatic",
                SavePolicy::Ask => "ask",
                SavePolicy::Never => "never",
            },
            u8::from(automatic_clipboard)
        ));
        fs::write(&temporary, text).map_err(|e| io_error("write settings", e))?;
        if let Err(e) = fs::rename(&temporary, &self.file) {
            let _ = fs::remove_file(&temporary);
            return Err(io_error("replace settings", e));
        }
        self.destination = destination;
        self.hotkeys = hotkeys;
        self.save_policy = save_policy;
        self.automatic_clipboard = automatic_clipboard;
        Ok(())
    }
}

fn parse_settings(text: &str) -> Result<(PathBuf, [HotkeyBinding; 4], SavePolicy, bool)> {
    let version3 = text.lines().next() == Some(SETTINGS_VERSION_3);
    let mut destination = None;
    let mut hotkeys = DEFAULT_HOTKEYS;
    let mut seen = [false; 4];
    let mut save_policy = SavePolicy::Automatic;
    let mut automatic_clipboard = true;
    for line in text.lines().skip(1) {
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name == "destination" {
            destination = Some(PathBuf::from(value));
            continue;
        }
        if name == "save_policy" {
            save_policy = match value {
                "automatic" => SavePolicy::Automatic,
                "ask" => SavePolicy::Ask,
                "never" => SavePolicy::Never,
                _ => return Err(AppError::message("read settings", "invalid save policy")),
            };
            continue;
        }
        if name == "automatic_clipboard" {
            automatic_clipboard = match value {
                "0" => false,
                "1" => true,
                _ => {
                    return Err(AppError::message(
                        "read settings",
                        "invalid automatic clipboard setting",
                    ));
                }
            };
            continue;
        }
        let Some(index) = ["rectangle", "freeform", "window", "fullscreen"]
            .iter()
            .position(|candidate| *candidate == name)
        else {
            continue;
        };
        let Some((modifiers, key)) = value.split_once(',') else {
            return Err(AppError::message(
                "read settings",
                format!("invalid {name} hotkey"),
            ));
        };
        hotkeys[index] = HotkeyBinding {
            modifiers: modifiers.parse().map_err(|_| {
                AppError::message("read settings", format!("invalid {name} modifiers"))
            })?,
            key: key
                .parse()
                .map_err(|_| AppError::message("read settings", format!("invalid {name} key")))?,
        };
        seen[index] = true;
    }
    let destination = destination
        .filter(|path| path.is_absolute())
        .ok_or_else(|| AppError::message("read settings", "missing or invalid destination"))?;
    if seen.iter().any(|seen| !seen) {
        return Err(AppError::message(
            "read settings",
            "incomplete hotkey settings",
        ));
    }
    if version3
        && (!text.lines().any(|line| line.starts_with("save_policy="))
            || !text
                .lines()
                .any(|line| line.starts_with("automatic_clipboard=")))
    {
        return Err(AppError::message(
            "read settings",
            "incomplete workflow settings",
        ));
    }
    validate_hotkeys(&hotkeys)?;
    Ok((destination, hotkeys, save_policy, automatic_clipboard))
}

pub fn validate_hotkeys(hotkeys: &[HotkeyBinding; 4]) -> Result<()> {
    for binding in hotkeys {
        if binding.key == 0 || binding.modifiers & !0x0F != 0 {
            return Err(AppError::message("hotkeys", "invalid key or modifier"));
        }
    }
    for index in 0..hotkeys.len() {
        if hotkeys[..index].contains(&hotkeys[index]) {
            return Err(AppError::message(
                "hotkeys",
                "two capture actions cannot use the same shortcut",
            ));
        }
    }
    Ok(())
}

/// Opens the Windows folder picker. Cancellation returns None.
pub fn choose_folder(owner: HWND, initial: &Path) -> Result<Option<PathBuf>> {
    // SAFETY: The COM dialog runs on the UI STA. Returned strings are freed with CoTaskMemFree.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| AppError::win32("folder dialog", e))?;
        let flags = dialog
            .GetOptions()
            .map_err(|e| AppError::win32("folder dialog options", e))?;
        dialog
            .SetOptions(flags | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
            .map_err(|e| AppError::win32("folder dialog options", e))?;
        let title: Vec<u16> = "Choose screenshot destination"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        dialog
            .SetTitle(PCWSTR(title.as_ptr()))
            .map_err(|e| AppError::win32("folder dialog title", e))?;
        if initial.is_dir() {
            let path: Vec<u16> = initial.as_os_str().encode_wide().chain(Some(0)).collect();
            let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None)
                .map_err(|e| AppError::win32("initial folder", e))?;
            dialog
                .SetFolder(&item)
                .map_err(|e| AppError::win32("initial folder", e))?;
        }
        if let Err(e) = dialog.Show(Some(owner)) {
            return if e.code().0 as u32 == 0x800704C7 {
                Ok(None)
            } else {
                Err(AppError::win32("folder dialog", e))
            };
        }
        let item = dialog
            .GetResult()
            .map_err(|e| AppError::win32("selected folder", e))?;
        let ptr = item
            .GetDisplayName(SIGDN_FILESYSPATH)
            .map_err(|e| AppError::win32("selected folder path", e))?;
        let path = ptr.to_string().map(PathBuf::from);
        CoTaskMemFree(Some(ptr.0.cast()));
        Ok(Some(path.map_err(|e| {
            AppError::message("selected folder", e.to_string())
        })?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_versioned_hotkeys_and_destination() {
        let text = "version=2\ndestination=C:\\Snips\nrectangle=3,120\nfreeform=1,44\nwindow=0,123\nfullscreen=4,65\n";
        let (destination, hotkeys, save_policy, automatic_clipboard) =
            parse_settings(text).unwrap();
        assert_eq!(destination, PathBuf::from(r"C:\Snips"));
        assert_eq!(
            hotkeys[0],
            HotkeyBinding {
                modifiers: 3,
                key: 120
            }
        );
        assert_eq!(
            hotkeys[2],
            HotkeyBinding {
                modifiers: 0,
                key: 123
            }
        );
        assert_eq!(save_policy, SavePolicy::Automatic);
        assert!(automatic_clipboard);
    }

    #[test]
    fn parses_saving_and_clipboard_preferences() {
        let text = "version=3\ndestination=C:\\Snips\nrectangle=3,120\nfreeform=3,119\nwindow=3,121\nfullscreen=3,122\nsave_policy=never\nautomatic_clipboard=0\n";
        let (_, _, policy, clipboard) = parse_settings(text).unwrap();
        assert_eq!(policy, SavePolicy::Never);
        assert!(!clipboard);
    }

    #[test]
    fn rejects_duplicate_or_invalid_hotkeys() {
        let mut duplicate = DEFAULT_HOTKEYS;
        duplicate[1] = duplicate[0];
        assert!(validate_hotkeys(&duplicate).is_err());
        let mut invalid = DEFAULT_HOTKEYS;
        invalid[0].modifiers = 0x10;
        assert!(validate_hotkeys(&invalid).is_err());
    }
}
