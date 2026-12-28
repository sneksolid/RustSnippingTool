# NativeSnippingTool

<p align="center"><img src="docs/images/project-banner.png" alt="NativeSnippingTool — a lightweight native Windows screenshot utility"></p>

<p align="center">
  <a href="https://github.com/sneksolid/RustSnippingTool/releases"><img alt="Latest release" src="https://img.shields.io/github/v/release/sneksolid/RustSnippingTool?include_prereleases&label=release"></a>
  <img alt="Windows x64" src="https://img.shields.io/badge/platform-Windows%20x64-0078D4">
  <img alt="Rust" src="https://img.shields.io/badge/language-Rust-orange">
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-green.svg"></a>
  <a href="https://github.com/sneksolid/RustSnippingTool/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/sneksolid/RustSnippingTool/actions/workflows/ci.yml/badge.svg?branch=main"></a>
</p>

Capture a region, edit it, then save or copy it—all through a small native Windows app. The resident stays out of the way until a global shortcut starts a snip. It uses Win32, D3D11, Direct2D and DirectComposition without a web UI or bundled runtime.

> **v0.1.0 is an early pre-release.** It has been exercised on one Windows 10 x64 PC. Some desktop workflows and a broad hardware matrix are still unverified; see [Compatibility](docs/COMPATIBILITY.md).

## What you can do

- Capture rectangular regions, freeform selections, windows and the full screen with configurable global shortcuts.
- Edit with crop, rotate, pen, highlighter, stroke eraser, undo and redo; zoom and pan around the image.
- Choose what happens when the editor closes: save automatically, ask for a destination, or skip automatic saving.
- Copy a new capture to the clipboard automatically or copy the current edited image with **Ctrl+C**.
- Keep the app resident without a tray icon; launch it again to open Settings.
- Use hardware rendering when available, with a complete WARP software-rendering initialization fallback.

## In the app

These are real captures of the native Settings window. The capture overlay and editor screenshots are not included yet because desktop automation could not safely interact with those windows in the publishing session.

| Settings overview | Hotkeys | Saving |
|---|---|---|
| ![Settings overview](docs/images/settings-overview.jpg) | ![Hotkey settings](docs/images/hotkey-settings.jpg) | ![Saving settings](docs/images/saving-settings.jpg) |

| Clipboard | Startup and background |
|---|---|
| ![Clipboard settings](docs/images/clipboard-settings.jpg) | ![Startup settings](docs/images/startup-settings.jpg) |

## Download

Get the current pre-release from [v0.1.0](https://github.com/sneksolid/RustSnippingTool/releases/tag/v0.1.0) or browse [GitHub Releases](https://github.com/sneksolid/RustSnippingTool/releases):

- `snipping-tool.exe` — standalone x64 executable.
- `snipping-tool-0.1.0-windows-x64.zip` — portable package containing `snipping-tool.exe`, `snipping-tool.exe.sha256`, an offline `README.md` quick start and `RELEASE_NOTES.md`. Extract all files into a writable folder and run `snipping-tool.exe`.
- `SHA256SUMS.txt` — SHA-256 hashes for the portable ZIP and its EXE entry.

No installer is provided. Windows system graphics and shell components are required; a separate Visual C++ runtime installer is not. The executable is unsigned and may trigger a SmartScreen prompt—verify its hash before running.

<details>
<summary>Verify SHA-256 checksums in PowerShell</summary>

Download `SHA256SUMS.txt` into the same folder as your downloaded release file(s), then run:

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

`True` confirms a match. The manifest's EXE entry is written as `snipping-tool-0.1.0-windows-x64/snipping-tool.exe`; that archived EXE is byte-for-byte identical to the standalone `snipping-tool.exe`, so the same hash covers both. Because of that subfolder path and CRLF line endings, plain `sha256sum -c SHA256SUMS.txt` fails in a flat download folder without adjusting the filename and line endings.

</details>

Naming: the repository is `RustSnippingTool`, docs and user-data paths use `NativeSnippingTool`, and the binary and window captions use `snipping-tool.exe` and “Snipping Tool”.

See [Installation](docs/INSTALLATION.md) for first launch, SmartScreen, updates and uninstall steps, and [User Guide](docs/USER_GUIDE.md) for the full workflow.

## Default shortcuts

| Action | Shortcut |
|---|---|
| Rectangular snip | `Ctrl+Shift+F9` |
| Freeform snip | `Ctrl+Shift+F8` |
| Window snip | `Ctrl+Shift+F10` |
| Fullscreen snip | `Ctrl+Shift+F11` |

Windows or another application can reserve a shortcut. Registration failures are shown in Settings; choose a different combination there if needed. The app does not take over `Win+Shift+S` by default.

## How it works

Native Windows windows and controls handle Settings, dialogs, hotkeys, clipboard and process lifetime. A named per-session mutex keeps one resident instance; a hidden Win32 window receives a second-launch Settings request. Capture combines GDI, Windows Graphics Capture and a `PrintWindow` fallback for supported window cases.

Rendering starts with D3D11 hardware acceleration. Direct2D and DirectWrite draw the UI into a DXGI composition swap chain connected through DirectComposition. If hardware initialization fails, the app retries the same rendering path using WARP. That fallback has passed on the development system, but it does not establish compatibility with every driver or Windows installation.

The editor keeps the captured bitmap and editing state separately. Crop, rotation and strokes are applied during export, keeping the source bitmap intact while the editor is open. See [Architecture](ARCHITECTURE.md) for module details and [Compatibility](docs/COMPATIBILITY.md) for tested versus untested configurations.

## Build from source

Requirements: Rust stable, the MSVC x64 target and Windows SDK/Visual Studio Build Tools with the Windows desktop headers and resource compiler.

```powershell
cargo fmt --check
cargo check --all-targets
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

More contributor details are in [CONTRIBUTING.md](CONTRIBUTING.md). The hosted workflow runs the same commands on Windows.

## Size and runtime

The v0.1.0 executable is **718,848 bytes**; its portable ZIP is **336,628 bytes**. One hidden-idle sample on the development host used about **10 MB working set**; this is a single sample, not peak memory. The release is x64, statically links the MSVC CRT, and has no VCRUNTIME140, MSVCP or UCRT imports. Windows graphics and shell DLLs remain system dependencies. See [Performance](docs/PERFORMANCE.md).

## Project status

This is an independent open-source project and is not affiliated with Microsoft. It is not a replacement for every Windows Snipping Tool feature. Video, OCR, AI, HDR preservation and annotation beyond the listed editor tools are outside the current scope.

- [Compatibility](docs/COMPATIBILITY.md)
- [Installation](docs/INSTALLATION.md)
- [User Guide](docs/USER_GUIDE.md)
- [Performance](docs/PERFORMANCE.md)
- [Release notes](CHANGELOG.md)
- [Contributing](CONTRIBUTING.md)
- [Security policy](SECURITY.md)
- [MIT License](LICENSE)
