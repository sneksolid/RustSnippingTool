# Installation

## Requirements

NativeSnippingTool targets 64-bit Windows 10 version 22H2, build 19045, and compatible newer x64 Windows versions. Newer Windows versions are not all independently tested. No installer or separate Visual C++ runtime package is included or required. Windows graphics, shell, common-dialog and clipboard system components are still required.

## Download and run

1. Open the [v0.1.0 pre-release](https://github.com/sneksolid/RustSnippingTool/releases/tag/v0.1.0) or the project's [GitHub Releases](https://github.com/sneksolid/RustSnippingTool/releases) page.
2. Download `snipping-tool.exe` (standalone) or `snipping-tool-0.1.0-windows-x64.zip` (portable package), plus `SHA256SUMS.txt` for verification.
3. For the ZIP, extract the files into a folder you can write to, such as a folder under your user profile. The ZIP extracts four files directly into that folder (no enclosing subfolder is required): `snipping-tool.exe`, `snipping-tool.exe.sha256`, an offline `README.md` quick start and `RELEASE_NOTES.md`.
4. Verify the SHA-256 hash before running. In PowerShell, with `SHA256SUMS.txt` beside the downloaded file(s):

   ```powershell
   $manifest = Get-Content .\SHA256SUMS.txt
   $expectedExe = ($manifest | Where-Object { $_ -match 'snipping-tool\.exe$' }).Split(' ')[0]
   $expectedZip = ($manifest | Where-Object { $_ -match '\.zip$' }).Split(' ')[0]

   if (Test-Path .\snipping-tool.exe) {
       "EXE matches: " + ((Get-FileHash .\snipping-tool.exe -Algorithm SHA256).Hash -eq $expectedExe.ToUpperInvariant())
   }
   if (Test-Path .\snipping-tool-0.1.0-windows-x64.zip) {
       "ZIP matches: " + ((Get-FileHash .\snipping-tool-0.1.0-windows-x64.zip -Algorithm SHA256).Hash -eq $expectedZip.ToUpperInvariant())
   }
   ```

   A result of `True` confirms a match. For reference, the standalone EXE's SHA-256 is `4a4faf82077bdc1b544e50886fc7dc216c368243c7828d4dd9ef24b4c8a542d1` and the portable ZIP's is `b0f74b4a1a6a15e87193fb5e41f943782cf407296689673a7c04b2416fab5d06`.

   **Why not plain `sha256sum -c SHA256SUMS.txt`?** The manifest's EXE line uses the packaging path `snipping-tool-0.1.0-windows-x64/snipping-tool.exe` (which is not how the flat ZIP or standalone download is laid out) and CRLF line endings. The EXE inside the ZIP is byte-for-byte identical to the standalone EXE, so the first hash applies to both once compared by filename as above. Inside an extracted ZIP, `snipping-tool.exe.sha256` instead lists `*snipping-tool.exe` directly; you can compare its hash value with `Get-FileHash .\snipping-tool.exe -Algorithm SHA256`.

5. Run `snipping-tool.exe`. The app starts as a hidden resident process; it does not show an idle main window or tray icon. Press a configured capture shortcut to begin, or launch the executable again to ask the resident to open Settings.

Naming note: the repository is named `RustSnippingTool`, while Settings and logs are stored under `%LOCALAPPDATA%\NativeSnippingTool` and the dialog title bar reads “Snipping Tool settings”. These belong to the same application.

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
