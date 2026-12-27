# NativeSnippingTool v0.1.0 — Initial Public Pre-release

## Features

- Native Windows x64 resident with configurable global rectangle, freeform, window and fullscreen capture shortcuts.
- Selection overlay and screenshot editor with fit/zoom/pan, crop, rotate, pen, highlighter, annotation eraser, undo and redo.
- Automatic, ask-on-close and no-automatic-save policies. In Automatic mode the original is queued immediately after capture and a separately edited output is queued when the editor closes if edits exist.
- Native image clipboard support, automatic-copy preference, manual Save and Save As.
- Single resident instance; a later launch requests Settings from the resident.
- Hardware D3D11/Direct2D/DirectWrite/DirectComposition rendering with WARP fallback after hardware initialization failure.
- GDI, Windows Graphics Capture and PrintWindow capture paths.

## Requirements and install

Windows 10 x64 22H2 (build 19045) is the baseline. Download the standalone executable or portable ZIP from Releases. Extract the ZIP to a writable folder and run `snipping-tool.exe`. No separate Visual C++ runtime installer is required; Windows graphics, shell, dialog, capture and clipboard components remain required. The executable is unsigned and may trigger SmartScreen.

## Compatibility and testing status

The candidate was built and launched on one Windows 10 Pro x64 19045.7850 system with an RTX 5060 and a 2560×1440 display at 120 DPI. Automated checks passed: format, all-target check, Clippy with warnings denied, 69 tests passed and 5 ignored, plus release build. The exact candidate started in hidden resident mode. Settings HWND creation, visibility and centering were observed. Windows denied foreground activation in one background-launch run and the app requested a taskbar flash.

Not every exact-candidate interactive workflow was verified in the publishing session. Capture-to-editor interaction, clipboard paste, all live save policies and startup toggle need additional desktop verification. Clean Windows installation, older Intel/AMD/NVIDIA GPUs, Microsoft Basic Display Adapter, low-memory systems, standard-user permission combinations and physical mixed-DPI/multi-monitor configurations were not qualified. This is not a universal compatibility claim.

## Performance and artifacts

- x64 executable: 718,848 bytes, static MSVC CRT, no VCRUNTIME140/MSVCP/UCRT imports in the inspected PE.
- Portable ZIP: 336,628 bytes.
- One hidden-idle sample used approximately 10 MB working set; this is not peak memory.
- SHA-256 values are in `SHA256SUMS.txt`.

See [Compatibility](docs/COMPATIBILITY.md), [Installation](docs/INSTALLATION.md), [User Guide](docs/USER_GUIDE.md) and [Performance](docs/PERFORMANCE.md).
