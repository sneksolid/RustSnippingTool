# Compatibility

## Target

The baseline is Windows 10 x64 22H2, build 19045. The release uses Windows APIs and system graphics components available on that baseline. Compatible newer Windows x64 versions are intended, but are not all tested. There is no supported 32-bit build.

## Evidence at v0.1.0

| Area | Status | Evidence / limit |
|---|---|---|
| Windows 10 x64 build 19045 | **Tested** | Development PC running Windows 10 Pro x64 19045.7850. |
| CPU | **Partially tested** | The development PC is x64. No broad Intel/AMD or older-CPU matrix has been run. The build does not intentionally target AVX/AVX2/AVX-512. |
| NVIDIA GPU | **Tested on one system** | RTX 5060 host; no claim for every NVIDIA generation or driver. |
| Intel/AMD graphics | **Not independently tested** | No physical Intel or AMD GPU qualification in this release. |
| Hardware graphics path | **Tested on one system** | D3D11, Direct2D/DirectWrite, DXGI composition swap chain and DirectComposition initialized on the RTX 5060 host. |
| WARP path | **Tested on one system** | Full rendering stack and forced-WARP monitor capture probes passed on the same host. Not a clean-machine or Basic Display Adapter test. |
| Microsoft Basic Display Adapter | **Not verified** | Do not infer support from WARP tests. |
| Single display, 2560×1440 at 120 DPI | **Tested** | Development host configuration. |
| Negative coordinates, mixed-DPI geometry, layout changes | **Automated/simulated** | Unit tests cover geometry and simulated topology/DPI changes. Physical mixed-DPI and multi-monitor configurations remain unverified. |
| Orientation and other resolutions | **Not independently tested** | No physical portrait/rotated-display matrix. |
| Clean Windows install | **Not tested** | No clean VM or clean machine was available for this release. |
| Standard-user / restricted permissions | **Not tested as a matrix** | Activation can be denied by Windows foreground policy; the app logs the result and requests a taskbar flash. |

## Graphics and capture

Hardware rendering is attempted first. If its initialization fails, the application attempts the complete graphics path with WARP. If both attempts fail, startup returns a controlled error. The app combines GDI and Windows Graphics Capture; `PrintWindow` is available as a window-capture fallback. Capture permissions, protected surfaces, drivers and Windows policy can affect what is returned. Protected content may be black, and WGC may show a Windows capture indicator.

## Known limitations

- No universal hardware compatibility claim is made. Older Intel, AMD and NVIDIA GPUs, Basic Display Adapter, low-memory systems, remote sessions and broad driver versions still need testing.
- Physical mixed-DPI/multi-monitor transitions and rotated displays need testing beyond the current automated geometry cases.
- HDR preservation is not supported.
- Windows may reserve global hotkeys; the app reports registration failures but cannot force ownership.
- The pre-release is unsigned and may trigger SmartScreen.

Please report hardware details and exact reproduction steps when filing a compatibility issue. Avoid attaching private screenshots or logs without checking their contents.
