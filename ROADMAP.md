# Roadmap

## Implemented

- Native Win32 application lifecycle, DPI awareness, dark Settings and editor UI.
- GDI and Windows Graphics Capture paths, with PrintWindow fallback for supported window capture cases.
- Full-virtual-desktop selection overlay with rectangular, freeform, window and fullscreen modes.
- D3D11, Direct2D/DirectWrite, DXGI composition swap chain and DirectComposition renderer with WARP initialization fallback.
- Non-destructive screenshot editing: fit/zoom/pan, crop, rotate, pen, highlighter, annotation eraser, undo and redo.
- Hidden resident process, single-instance mutex and second-launch Settings activation. The Settings dialog reuses its HWND, restores if minimized, centers in the primary work area, attempts foreground activation and flashes its taskbar button when Windows denies foreground ownership.
- Configurable RegisterHotKey capture bindings, persistent settings, three close-time save policies and independent clipboard preference.
- Portable x64 release packaging and static CRT linkage.

## Open verification work

Milestone 9 implementation is in source, but v0.1.0 is a pre-release rather than fully qualified release. Exact-candidate desktop testing still needs to cover the capture-to-editor path, clipboard paste, all three saving policies and startup toggle. The current publishing session could not inject keyboard input across the app's elevation boundary. See [Development](DEVELOPMENT.md) for test-by-test status.

Hardware qualification also remains open for clean Windows installations, older Intel/AMD/NVIDIA generations, Basic Display Adapter, low-memory systems, standard-user permission combinations, physical mixed-DPI/multi-monitor configurations, alternate resolutions and remote sessions. Automated geometry tests and a WARP run do not replace those tests.

## No work started

No video recording, OCR, AI features or unrelated milestone work is included in v0.1.0.
