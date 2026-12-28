# Architecture

Status: Accepted 2026-12-27 with conditions (see `DECISIONS.md`). Windows 10 x64 22H2 (build 19045) compatibility is a hard gate for every feature and dependency.

## Target

- Windows 10 x64 22H2 (build 19045), Rust stable (`x86_64-pc-windows-msvc`), native Win32.

- Screenshots only; no video. No Electron, Tauri/WebView, Python, or extra runtime.

- Process is Per-Monitor-V2 DPI aware. Capture/selection geometry uses physical pixels; UI layout uses DIPs.

## UI stack (recommended)

Win32 shell with a custom Direct2D UI:

- Each top-level surface: D3D11 device -> DXGI composition swap chain (BGRA8, premultiplied) -> Direct2D device context and DirectWrite -> DirectComposition visual on a `WS_EX_NOREDIRECTIONBITMAP` HWND.

- Custom non-client title bar (`WM_NCCALCSIZE` / `WM_NCHITTEST`), rounded surfaces, and soft shadow drawn inside the composition surface.

- Windows 11 palette and metrics approximated on Windows 10 using system fonts (`Segoe UI` fallback, not `Segoe UI Variable`) and embedded vector icon geometries.

- `ui` is a minimal, app-specific chrome layer for the editor window: DIP layout, hit-testing and keyboard navigation state. Settings uses native Win32 dialog controls from `assets/app.rc`. Tooltips and UI Automation providers are planned target scope, not implemented in v0.1.0. This is not a general-purpose UI framework; add only widgets required by approved screens. No third-party UI toolkit.

Evaluated alternatives:

| Option | Assessment |

| --- | --- |

| WinUI 3 / Windows App SDK | Runs on Win10 1809+, but has no official Rust UI projection; adds a runtime and C++/WinRT bridging. Win11-only Mica and DWM rounded corners are still unavailable on Win10, so a Snipping Tool-style surface needs custom drawing anyway. |

| Rust GUI toolkits (egui, Slint, iced, ...) | Extra renderer/abstraction, weak native Windows behavior and accessibility integration; fighting the toolkit for Win11 fidelity. |

| Electron / Tauri / WebView | Prohibited; extra runtime and not native. |

| Win32 + Direct2D/DirectWrite + DirectComposition | Full control over fidelity, native input/DPI behavior, official Rust bindings via `windows`. Cost: we own widgets and UI Automation. **Selected.** |

Windows 10 visual limits (documented, not worked around with undocumented APIs):

- `DWMWA_SYSTEMBACKDROP_TYPE` (Mica) requires Windows 11 build 22621; `DWMWA_WINDOW_CORNER_PREFERENCE` requires Windows 11 build 22000. Use custom surfaces/shadow instead.

- `Segoe Fluent Icons` and `Segoe UI Variable` are not guaranteed on Windows 10. Icons are vector assets; typography uses Win10 fonts with tuned metrics.

- Full keyboard operation and UI Automation providers for the custom UI remain target requirements rather than completed v0.1.0 functionality.

## Capture strategy (hybrid)

| Mode | Primary | Fallback |

| --- | --- | --- |

| Rectangular, freeform, fullscreen | GDI desktop snapshot | WGC monitor capture |

| Single window | Windows Graphics Capture (WGC) | `PrintWindow(PW_RENDERFULLCONTENT)` |

### Desktop capture and selection overlay

1. Hide the app's visible windows, let DWM compose (`DwmFlush`), then apply the optional delay.

2. GDI captures the whole virtual desktop in physical pixels: display DC, top-down `CreateDIBSection`, `BitBlt(SRCCOPY | CAPTUREBLT)`. `CAPTUREBLT` includes layered windows. Compose the cursor separately with `GetCursorInfo` / `DrawIconEx` when cursor capture is enabled.

3. Show one topmost, borderless overlay across the virtual desktop, painting the frozen snapshot, dimming outside the selection, handles, hint text, and size readout. Selections are cropped from the same frozen bitmap, so selection and result match 1:1 with no second capture.

4. Fullscreen mode selects the monitor under the cursor and crops it from the snapshot. Rectangular and freeform modes crop by selection bounds/polygon. `Esc` cancels and releases the snapshot.

5. Mixed-DPI and negative virtual-screen coordinates stay in physical pixels. The overlay renders its frozen frame in physical-pixel space; toolbar metrics scale by the active monitor DPI.

WGC monitor capture (`IGraphicsCaptureItemInterop::CreateForMonitor`, Windows 10 1903+) is the fallback if the GDI snapshot fails. DXGI Desktop Duplication is not used: it is per-output streaming machinery with stricter configuration requirements and no advantage for one-shot screenshots.

### Window capture

- Hit-testing enumerates top-level windows in z-order and ignores the app's own overlay. Eligible windows are visible, not cloaked (`DWMWA_CLOAKED`), and not tool windows.

- Create the WGC item with `IGraphicsCaptureItemInterop::CreateForWindow` (Windows 10 1903+). `GraphicsCaptureItem::TryCreateFromWindowId` is not available on Windows 10 22H2 (19045).

- Capture with a D3D11 frame pool (`CreateFreeThreaded`), wait for the first frame with a timeout, copy to a staging texture, and read back BGRA8 pixels while honoring row pitch. Set cursor inclusion through `IGraphicsCaptureSession2::IsCursorCaptureEnabled` (Windows 10 2004+). Close frame, pool, and session immediately after readback.

- Fallback: `PrintWindow(PW_RENDERFULLCONTENT)` is strictly a best-effort fallback, never primary. Use it only when WGC is unavailable or fails. It offers no content guarantee and can block on unresponsive targets, so run it off the UI thread behind an unresponsive-window check and return a clear capture error on failure; account for DWM extended frame bounds.

- Known Windows 10 limitation: the WGC capture indicator cannot be disabled on 19045 (`IsBorderRequired` / `GraphicsCaptureAccess` require build 20348+). Window capture may briefly show the system indicator; it is not part of the captured pixels. No undocumented border suppression.

- Protected/DRM content may capture black in any API; do not bypass it. Initial pixel pipeline is 8-bit SDR; HDR preservation is out of scope for the first release.

## Data and ownership

- Canonical image: `Bitmap { width, height, stride, pixels }` with top-down 32-bit BGRA8, premultiplied alpha, sRGB. GDI produces opaque pixels; WGC produces BGRA8; freeform masking uses alpha. Before passing non-opaque rows to WIC's `32bppBGRA` PNG encoder, `io` converts premultiplied color channels to straight alpha in a scratch buffer; WIC test-only decoders cover round-trip checks.

- UI thread owns HWNDs, widgets, UI state, D3D/D2D/DirectComposition resources. Capture/readback/encoding run on `std::thread` workers and return results through `mpsc` plus a `WM_APP` wake-up. No async runtime.

- COM and Win32 handles use RAII wrappers. `unsafe` is confined to FFI call sites in `platform`, `gfx`, `capture`, and `io`; the rest is safe Rust.

- D3D device loss recreates device-dependent resources from safe state. Capture resources are one-shot and dropped after readback.
- UI graphics initialization tries the complete hardware path first, then the complete WARP path if any initialization stage fails. Both errors are reported if neither succeeds. WARP rendering does not guarantee WGC capture availability.
- Screenshot uploads use device-limited tiles with overlapping edge pixels. Desktop previews are bounded by the device limits and a 32-megapixel surface budget. Oversized previews are resampled for display while selection and export retain physical source pixels.
- Device loss rebuilds graphics resources from the retained CPU screenshot and editor state. Individual canonical images are limited to 2 GiB. GDI captures large desktops in bounded tiles.

## Editor model

- `editor` owns a document: base bitmap, ordered vector annotations, crop/rotate state, and an undo/redo command stack.

- D2D renders the document for display. Background export rasterizes an immutable document snapshot and `io` encodes it with WIC. Keeping annotations vector until copy/save preserves editability.

- The editor currently owns the original bitmap, a source-coordinate crop, quarter turns and ordered vector strokes. Undo/redo stores document states sharing immutable strokes. Direct2D draws the uploaded source and strokes with the same view transform. Crop and rotation leave the original bitmap intact. The eraser removes whole strokes.

- The main window routes pointer gestures to the editor. Fit, zoom and right-drag pan affect the view only. Crop commits on mouse-up and can be undone.

## Saving and platform integration

- Close-time and immediate exports follow the selected save policy on a serialized worker: **Automatic** queues the immutable original once capture completes and queues a separate final snapshot on editor close only if edits remain; **Ask** opens Save As on editor close (cancellation or dialog failure keeps the editor open); **Never** performs no close-time file write. Manual Save and Save As submit independent immutable snapshots while the editor is open.

- WIC encodes PNG in memory. The worker creates files exclusively, adding a suffix on collisions. Originals and edited versions have separate names. An unavailable destination returns a visible error; it never redirects screenshots to another folder.

- Clipboard export publishes registered PNG and a bottom-up 24-bit DIB on the UI thread. The DIB composites transparency over white for compatibility.

- Native shell dialogs select the destination and Save As path. The destination is stored under LocalAppData/NativeSnippingTool. Global shortcuts use RegisterHotKey and report registration conflicts. The resident process starts with its native owner window hidden, holds a named single-instance mutex, and receives second-launch Settings requests through a private window message. The owner window is shown only for a screenshot editor; the save worker is created only when the first export or clipboard job is submitted.

## Project structure

Single package `snipping-tool`, library root for testable modules plus thin binary entry:

```text

Cargo.toml

build.rs                 # embed manifest, icon, version resource

assets/                  # app.manifest (PMv2), .rc, icon

src/

  main.rs                # entry, COM init, app bootstrap

  lib.rs                 # module exports

  app.rs                 # app state machine, commands, window coordination

  platform/              # Win32 window/message loop, DPI/monitors, DWM, clipboard, dialogs, hotkeys
  platform/resident.rs   # single-instance resident process and hidden-window Settings IPC

  gfx/                   # D3D11/DXGI/D2D/DirectWrite/DirectComposition, WIC bridge, theme, icons

  ui/                    # editor chrome/file-bar layout, hit-testing, keyboard nav state

  capture/               # coordinator, GDI desktop snapshot, WGC window/monitor, PrintWindow, cursor

  overlay.rs             # frozen-frame multi-monitor selection overlay

  editor/                # document, tools, annotations, undo/redo

  image.rs               # Bitmap and pixel operations

  io/                    # WIC PNG encoding and background save/clipboard worker

  settings.rs            # versioned user settings, hotkeys and screenshot workflow policies
  settings_ui.rs         # native settings dialog, hotkey recording and sign-in launch option

```

Core flow: `global hotkey -> hidden owner window -> freeze desktop/target -> selection overlay -> Bitmap -> editor -> copy/save -> hide owner window`.

The named mutex enforces one resident process. A duplicate launch posts a Settings request to the hidden owner window. No tray icon or idle taskbar window is created. The editor reuses the owner HWND and is visible as a normal taskbar window only while open. Hotkeys use `RegisterHotKey`; settings persist four actions, startup registration, save policy, clipboard preference and destination. Save and clipboard work is queued on a worker created on demand and shut down after it becomes idle while the app is hidden.

Automatic save queues an immutable original immediately after capture and saves an edited final separately when the editor closes. Ask opens Save As on close; Never performs no close-time file save. Clipboard copying is independent and can run automatically after capture or manually from the editor.

## Display layout and capability checks

The platform display module snapshots monitor bounds and effective DPI in a scoped per-monitor-V2 thread context. Capture compares snapshots before and after acquisition, and selection checks again before resolving the result. Display and DPI change messages invalidate the frozen overlay. Window capture workers also use physical coordinates.

Graphics initialization retains the negotiated feature-level and BGRA checks. DXGI adapter metadata identifies software rendering and reports dedicated and shared memory for diagnostics. Vendor and memory values do not determine eligibility.
