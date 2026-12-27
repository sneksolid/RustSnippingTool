# Development and verification

## Build prerequisites

- 64-bit Windows 10 22H2 (build 19045) or a compatible newer Windows x64 system for runtime work.
- Stable Rust with the `x86_64-pc-windows-msvc` target, `rustfmt` and Clippy.
- Visual Studio Build Tools / Windows SDK with the MSVC linker, Windows SDK libraries and resource compiler (`rc.exe`). Run commands from a Visual Studio Developer PowerShell or a shell initialized with `VsDevCmd.bat -arch=x64`; the build script compiles `assets/app.rc` with `rc.exe`.

## Local checks

```powershell
cargo fmt --check
cargo check --all-targets
cargo clippy --all-targets -- -D warnings
cargo test
cargo build
cargo build --release
```

The GitHub Actions workflow runs formatting, all-target check, Clippy, tests and release build on `windows-latest` after initializing the MSVC/Windows SDK environment. It does not publish a release on push.

Some tests call live Windows desktop APIs. Their result can vary in a service session, restricted desktop or locked session. Report denied/unavailable desktop access separately from a product failure; do not silently count those cases as passed.

## Source layout

- `src/capture/`: GDI, Windows Graphics Capture, window enumeration and PrintWindow fallback.
- `src/overlay.rs`: selection state and mode logic.
- `src/gfx/`: D3D11 setup, Direct2D/DirectWrite rendering, DXGI composition swap chain and DirectComposition.
- `src/editor/`: document state, editing commands and export.
- `src/platform/`: native windows, DPI/display layout, clipboard, global hotkeys, resident IPC and activation logging.
- `src/settings.rs` and `src/settings_ui.rs`: persisted user preferences and native Settings dialog.
- `src/io/`: PNG encoding and asynchronous save/copy jobs.
- `assets/`: native icon, resource script and Windows manifest.

## v0.1.0 verification record

### Automated

On the clean publishing copy, `cargo fmt --check`, `cargo check --all-targets`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and `cargo build --release` passed when run inside the MSVC developer environment. The test suite reported **69 passed, 0 failed, 5 ignored**. Ignored cases include interactive graphics/WARP probes and optional image-export probes.

### Desktop and rendering evidence

- The exact 718,848-byte release executable launched in hidden resident mode on Windows 10 Pro x64 build 19045.7850.
- Hardware rendering and forced WARP probes exercised D3D11, Direct2D/DirectWrite, DXGI composition swap chain and DirectComposition on the development system. A forced-WARP monitor capture probe returned an image. These are one-host results, not a broad GPU qualification.
- The Settings activation path recorded a valid HWND, successful initialization, on-screen centered bounds and visible state. Both foreground-permitted and denied paths, existing-window reuse and minimized restoration were verified in earlier Milestone 9 activation work. The current denied path requested a taskbar flash; its visual rendering was not confirmed in this session.
- The publishing session's keyboard injection was blocked across the app's elevation boundary. Exact-candidate rectangle-to-editor interaction, clipboard paste, all live close-save policies and startup toggle were not verified here. Earlier work verified Settings persistence, hotkey registration error reporting, source-level save-policy cases and manual image copy in Paint, but those checks do not substitute for the missing exact-candidate flows.

### Hardware and compatibility limits

The test system had an RTX 5060 and one 2560×1440 display at 120 DPI. No clean Windows VM or broad physical hardware matrix was available. Older Intel, AMD and NVIDIA GPUs, Microsoft Basic Display Adapter, low-memory devices, remote sessions, standard-user permission combinations and physical mixed-DPI/multi-monitor configurations remain unverified. Unit tests cover negative-coordinate geometry, DPI conversions, display layout changes and simulated topology changes.

### Release artifact

The executable is 718,848 bytes, x64 Windows GUI, and statically links the MSVC CRT. The inspected PE had no VCRUNTIME140, MSVCP or UCRT imports. It still uses Windows-provided graphics, shell, dialog, capture and clipboard components. The portable ZIP is 336,628 bytes; its executable entry was checked against the standalone executable hash. See [RELEASE.md](RELEASE.md) and [RELEASE_NOTES.md](RELEASE_NOTES.md).

One hidden-idle sample used approximately 10 MB working set. This is not peak memory and is not a cross-hardware benchmark.
