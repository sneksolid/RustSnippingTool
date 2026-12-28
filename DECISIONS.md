# Decisions

Status: Accepted 2026-12-27, with the approval conditions below. All architectural decisions remain recorded here.

## Approval conditions (2026-12-27)

1. Keep Win32 + Direct2D + DirectWrite + DirectComposition.

2. Keep hybrid GDI + Windows Graphics Capture capture.

3. Treat `PrintWindow` strictly as a best-effort fallback.

4. Keep the custom widget system minimal; it is not a general-purpose UI framework.

5. Preserve Windows 10 22H2 compatibility as a hard requirement.

6. Keep all architectural decisions documented.

## D1 - Native Win32 with custom Direct2D/DirectComposition UI

**Decision:** Build the UI on Win32 windows, with D3D11 -> DXGI composition swap chain -> Direct2D/DirectWrite -> DirectComposition surfaces, and a minimal, app-specific widget layer. The widget layer covers only widgets required by approved screens; it is not a general-purpose UI framework.

**Reasons:**

- Only this gives direct control over the Win11 Snipping Tool look (rounded surfaces, shadow, custom title bar, animations, exact metrics).

- `windows` is Microsoft's maintained Rust projection; no extra runtime or JS engine.

- WinUI 3 runs on Win10 1809+, but has no first-party Rust UI support and still cannot supply Win11 Mica/DWM corners on Win10. Its runtime and C++/WinRT bridge add cost without removing custom drawing.

- Third-party Rust UI toolkits would be fought for native Windows behavior, DPI, input, and accessibility.

**Cost accepted:** We implement only the minimal widgets needed for this app, their focus/keyboard handling, and UI Automation; no general-purpose widget toolkit.

## D2 - Hybrid capture: GDI desktop + WGC window

**Decision:** GDI `BitBlt(SRCCOPY | CAPTUREBLT)` for rectangular/freeform/fullscreen desktop snapshots; WGC via `IGraphicsCaptureItemInterop::CreateForWindow` for window capture; WGC monitor capture as desktop fallback; `PrintWindow(PW_RENDERFULLCONTENT)` strictly as a best-effort window-capture fallback, never primary.

**Reasons:**

- GDI is synchronous, works across the entire virtual desktop in one call, and gives a 1:1 frozen frame for the selection overlay. `CAPTUREBLT` includes layered windows.

- WGC captures occluded windows and DirectComposition/DirectX content, which desktop cropping cannot.

- Both APIs exist on Windows 10 22H2 (19045): WGC interop requires 1903+; `IsCursorCaptureEnabled` requires 2004+.

- DXGI Desktop Duplication is per-output streaming and fails in more configurations; unnecessary for one-shot screenshots.

**Compatibility constraints:**

- Use COM interop (`IGraphicsCaptureItemInterop`), not `TryCreateFromWindowId`/`TryCreateFromDisplayId` (20348+).

- `IsBorderRequired` is unavailable on 19045 (requires 20348+), so the system capture indicator may appear briefly during window capture. No undocumented bypass.

- Use `PW_RENDERFULLCONTENT` strictly as a best-effort fallback (never primary); it gives no content guarantee and can block on unresponsive targets, so run it off the UI thread behind a responsiveness check and return a clear error if it fails.

- Protected content is not bypassed; HDR color preservation is deferred.

References:

- https://learn.microsoft.com/windows/win32/api/windows.graphics.capture.interop/nf-windows-graphics-capture-interop-igraphicscaptureiteminterop-createforwindow

- https://learn.microsoft.com/uwp/api/windows.graphics.capture.graphicscapturesession.iscursorcaptureenabled

- https://learn.microsoft.com/uwp/api/windows.graphics.capture.graphicscapturesession.isborderrequired

- https://learn.microsoft.com/windows/win32/api/wingdi/nf-wingdi-bitblt

## D3 - Frozen desktop, one virtual-desktop overlay

**Decision:** Freeze the virtual desktop with GDI; one topmost overlay window spans the virtual desktop and paints the frozen frame with dimming. All capture modes crop from that frozen data.

**Reasons:**

- No race between selection and capture, no self-capture of the overlay, and no per-pixel transparent overlay window.

- Handles multiple monitors and negative coordinates in physical pixels; no live-composition dependencies.

- Selection geometry maps directly to output pixels.

**Cost:** The overlay shows a static frame rather than live motion while selecting. Cursor is composited into the frozen snapshot once at snapshot time.

## D4 - PMv2 DPI and physical-pixel capture coordinates

**Decision:** Manifest declares Per-Monitor-V2 awareness. Capture, overlay, and crop math use physical pixels; only widget layout uses DIPs.

**Reasons:** Avoids bitmap stretching and off-by-scale bugs on 125%/150% and mixed-DPI setups. All monitor rectangles come from Win32 physical coordinates (`EnumDisplayMonitors`, virtual-screen metrics); no implicit DPI virtualization.

## D5 - WIC for image I/O, Win32 clipboard, no image crate

**Decision:** Use WIC for PNG/JPEG encode/decode, Direct2D bitmaps for rendering, and Win32 clipboard formats (`CF_DIBV5`/`CF_DIB` plus registered PNG) for copy/paste.

**v0.1.0 implementation note:** Production `io` exports PNG via WIC only (WIC decode is used in round-trip tests); clipboard export publishes registered `PNG` and `CF_DIB` (bottom-up 24-bit DIB composited over white), without `CF_DIBV5` or a JPEG file export path.

**Reasons:** Format support is built into Windows, preserving a minimal dependency set and correct color/alpha handling. Avoids pulling in a large pure-Rust codec stack.

## D6 - Dependencies and threading

**Decision:** Runtime dependency starts with `windows` only, with only required features enabled. Settings use native Windows facilities; additional crates require justification. UI runs on the main thread; capture/readback/encoding use `std::thread` + `mpsc` + `WM_APP`; no async runtime.

**Reasons:** Minimal binary/runtime footprint, predictable Windows message/COM ownership, and straightforward failure handling.

## D7 - Windows 10 visual compatibility

**Decision:** Reproduce the Win11 Snipping Tool with custom-rendered surfaces, Win11 palette/metrics, Win10 system fonts, and vector icons. Do not call undocumented DWM/backdrop APIs.

**Reasons:** Documented Win10 APIs cannot provide Mica or native rounded corners. Custom drawing gives the closest deterministic result across Windows 10 22H2 machines without relying on fragile internals.

## D8 - Windows 10 22H2 compatibility gate

**Decision:** Every API, dependency, and feature must work on Windows 10 x64 22H2 (build 19045). Do not require Win11-only APIs. Optional capabilities require runtime detection and a real fallback. Any change that breaks 19045 support is rejected.

**Reasons:** Windows 10 22H2 is the fixed target platform; compatibility is a hard requirement, not a best-effort goal.

## D9 - Minimum storage footprint

**Decision:** Minimize total deployed storage footprint (release executable, bundled assets, dependencies, and runtime requirements) without blindly sacrificing performance or reliability.

- Baseline release executable (end of Milestone 3B, 2026-12-27): `227,840 bytes` (`222.5 KiB`) with default Cargo release profile; bundled `assets/` total `17,063 bytes` (`app.ico` 15,086 B, `app.manifest` 1,074 B, `app.rc` 903 B).

- Initial release profile uses conservative, non-destructive optimizations: `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, retaining `opt-level = 3` (to preserve pixel-loop throughput) and standard MSVC unwinding (`panic = "unwind"`).

- No extra crates, bundled runtimes, fonts, or large binary assets without concrete justification. Re-check release executable size at every milestone.

## D10 - Non-destructive screenshot editor

Keep the captured bitmap immutable and store crop bounds, quarter turns and vector strokes in source coordinates. Direct2D renders the bitmap and strokes through a shared transform. Undo and redo retain document states with shared strokes. The eraser removes whole strokes, including those crossed between pointer samples. View zoom and pan do not modify the document.

## D11 - Background PNG saves and native integration

Queue the original immediately after capture and export committed edits separately from immutable snapshots. WIC provides PNG encoding without a codec dependency. Exclusive file creation protects originals and existing files. Use native folder and file dialogs, registered global hotkeys, and PNG plus DIB clipboard formats.

The release profile now uses `opt-level = "s"` with thin LTO, one codegen unit and symbol stripping. A 2560×1440, 20-stroke synthetic export probe measured approximately 28 ms rasterization and 59 ms PNG encoding with `s`, versus 22–23 ms and 58–61 ms with level 3. The smaller profile reduces the release binary by approximately 55 KiB while leaving interactive D2D rendering unchanged. Re-evaluate if real workloads expose a bottleneck.

## D12 - Runtime deployment and graphics reliability

Build x64 MSVC targets with `+crt-static` in `.cargo/config.toml`. The default dynamic CRT linked VCRUNTIME140 for memory operations and MSVC exception/unwind support. Static linking increases the executable size but removes the VC runtime deployment prerequisite without an installer. Recheck imports and size on release builds.

Keep hardware acceleration first. Retry the entire D3D11, Direct2D/DirectWrite, DXGI and DirectComposition initialization with WARP after a hardware-path failure. Report both errors if initialization fails. The permanent hardware goal is broad practical Windows 10 x64 support. Validate additional GPU and display configurations before claiming compatibility.

## D13 - Bounded graphics and image memory

Query the Direct2D bitmap limit and constrain it by the D3D feature level. Upload source images in tiles with a one-pixel overlap for filtering. Bound desktop preview surfaces to device limits and 32 megapixels, scaling the preview through DirectComposition when necessary. The original remains at full resolution for selection and export.

Capture large GDI regions in tiles, which can introduce slight timing differences between tiles. Limit individual CPU images to 2 GiB and return errors for unsupported sizes. Stream PNG conversion in batches and rasterize edits into the final rotated output with bounded coverage strips.

## D14 - Physical display snapshots and capability-based selection

Use scoped per-monitor-V2 awareness and window-associated DPI for monitor snapshots. Reject captures or selections spanning a layout or DPI change because the frozen pixels no longer share the current coordinate system. Retry capture on user request.

Keep the existing minimum feature level and full-stack WARP fallback. Report DXGI software flags and memory for diagnostics without gating on vendor or dedicated VRAM. Validate older hardware and Basic Display Adapter separately from WARP tests.

## D16 - Invisible resident process and activation

Keep the existing native Win32 owner window as the event target, but create it hidden and do not add a notification icon or a taskbar window while idle. The named mutex selects one process; a duplicate launch posts a Settings request to the owner's hidden HWND. The same window is shown for an editor and hidden again when that editor closes. Defer the serialized export thread until a job is first submitted. Windows releases process-owned hotkeys and handles after Task Manager termination.

This supersedes the tray-menu and resident Exit behavior described in D15. D15's destination failure and collision protections remain in force.

## D17 - Configurable event-driven capture hotkeys

Use native `RegisterHotKey` for the four supported capture actions. Persist each key/modifier pair; reject invalid and duplicate bindings before saving; report OS registration failures per action. Settings uses a native key-recording control and applies updates immediately. Do not poll keyboard input or claim OS-reserved combinations such as Win+Shift+S.

## D18 - Explicit close-time saving and independent clipboard behavior

Persist one of three close policies: Automatic, Ask, or Never. Automatic keeps the established immediate original save and writes a distinct final image only when edits exist. Ask opens Save As at close and keeps the editor open if the dialog is cancelled or fails. Never skips close-time file output. Manual saving and clipboard export remain available in all modes; automatic clipboard copy is independently configurable and enabled by default. Exclusive creation and existing collision suffix handling prevent silent overwrite.

## D19 - Hidden lifecycle with temporary editor visibility

Use the one native owner HWND for IPC, registered hotkeys and the visible editor. Keep it hidden, without a taskbar button, while idle; show it for capture/editor and hide it after close. Reuse the existing rendering and capture stack only when a capture/editor is active. The resident process and hotkeys remain alive between screenshot sessions.

## D15 - Resident capture and explicit destination failures

> **Partially superseded (listed after D19 for historical append order):** D16 removed the notification-area/tray menu and idle Exit path; D17 replaced automatic `Win+Shift+S` registration with four configurable capture bindings; D18 made close-time saving policy-dependent. The exclusive file creation, collision suffix and explicit destination-failure rules below remain in force.

Use the existing native Win32 shell for a settings dialog and a small resident process. A named mutex enforces one owner; a notification-area menu provides capture, open, settings and exit commands. Register Win+Shift+S when the OS allows it and visibly report a registration conflict rather than claiming ownership. Windows 10's built-in Snipping Tool may already own this shortcut; keep the app's registered Ctrl+Shift+F9 alternative available.

After a completed selection, open the editor directly. Queue the original screenshot to the configured directory and return an explicit error if that directory is unavailable. Never silently redirect originals or edited images to a default folder. Keep existing exclusive file creation and collision suffix behavior.
