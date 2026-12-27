# Installation

## Requirements

NativeSnippingTool targets 64-bit Windows 10 version 22H2, build 19045, and compatible newer x64 Windows versions. Newer Windows versions are not all independently tested. No installer or separate Visual C++ runtime package is included or required. Windows graphics, shell, common-dialog and clipboard system components are still required.

## Download and run

1. Open the project's [GitHub Releases](https://github.com/sneksolid/RustSnippingTool/releases) page.
2. Download either `snipping-tool.exe` or `snipping-tool-0.1.0-windows-x64.zip`.
3. For the ZIP, extract the files into a folder you can write to, such as a folder under your user profile. Keep `snipping-tool.exe` beside the checksum/readme files if you want the release notes nearby.
4. Optionally verify the download with `SHA256SUMS.txt` and Windows `Get-FileHash`:

   ```powershell
   Get-FileHash .\snipping-tool.exe -Algorithm SHA256
   ```

5. Run `snipping-tool.exe`. The app starts as a hidden resident process; it does not show an idle main window or tray icon. Press a configured capture shortcut to begin, or launch the executable again to ask the resident to open Settings.

Windows may show SmartScreen because the v0.1.0 executable is unsigned. Check that the file came from the project's release page and that its SHA-256 matches the published manifest. Do not disable Defender or bypass a security warning for a file whose origin you cannot verify. If your organization blocks unsigned apps, follow its policy.

## First setup

1. Launch the executable a second time to open Settings.
2. In **Hotkeys**, choose a shortcut button and press the desired key combination when prompted. Registration can fail if Windows or another app owns that combination; choose another key if Settings reports a conflict.
3. In **Screenshot folder**, browse to an existing destination folder. The default is the Pictures folder's `Snips` subfolder.
4. In **Saving**, choose **Automatically save**, **Ask where to save**, or **Never automatically save**. Read the distinctions in the [saving section of the User Guide](USER_GUIDE.md#saving).
5. In **Clipboard**, leave automatic copying enabled or turn it off. Manual **Ctrl+C** in the editor remains available.
6. Enable **Start with Windows** only if you want the resident started at sign-in. Settings changes take effect when saved.

## User data and updates

Settings are stored in `%LOCALAPPDATA%\NativeSnippingTool\settings.txt`; activation diagnostics are appended to `%LOCALAPPDATA%\NativeSnippingTool\activation.log`. Screenshots are written to the selected folder, not beside the executable. Settings and screenshots are separate from the application directory and survive replacing or deleting the executable. Installing a newer portable build does not intentionally remove them.

To update, download and verify the newer release, close or end the old resident process, then replace the executable/release files. Start the new executable. Existing settings remain in the per-user data folder; check the release notes for configuration changes.

## Uninstall

1. If **Start with Windows** is enabled, launch the app to open Settings and disable it.
2. Close the editor if it is open. End `snipping-tool.exe` in Task Manager → **Details** if the resident is still running.
3. Delete the executable and the files extracted with it.
4. Screenshots and `%LOCALAPPDATA%\NativeSnippingTool` settings/log files remain. Delete those separately only if you want to remove your user data.

## Troubleshooting launch problems

- **Nothing appears after launch:** the resident is designed to stay hidden. Press a configured shortcut or launch it again to open Settings. If Windows denies foreground activation, look for the flashing taskbar button and select it.
- **Windows says the app cannot run:** confirm the machine is x64 and meets the Windows version requirement. Check organizational app-control policy and the exact release hash.
- **Graphics initialization error:** update the display driver through the PC or GPU vendor's supported channel and try again. Hardware rendering and WARP are attempted; if both paths fail, the application reports an error.
- **Shortcut does nothing:** open Settings from a second launch and check the registration status. Some combinations are reserved or already in use.
- **A screenshot was not saved:** confirm the selected directory exists and is writable, then inspect the visible error. The app does not silently redirect a failed save to another folder.

For a reproducible issue, include the Windows build, GPU and driver, capture mode, steps, and relevant non-sensitive errors. Do not attach screenshots or logs containing private data without reviewing them first. See [Security](../SECURITY.md) for vulnerability reporting.
