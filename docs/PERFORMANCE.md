# Performance and footprint

## Release footprint

| Measurement | v0.1.0 observation |
|---|---:|
| Standalone x64 executable | 718,848 bytes |
| Corrected portable ZIP | 336,628 bytes |
| Hidden resident working set | approximately 10 MB in one development-host sample |

The working-set figure is a single idle sample on Windows 10 x64 build 19045.7850 with an RTX 5060 and one 2560×1440 display at 120 DPI. It is not a peak-memory benchmark and does not describe high-resolution capture or editing. Memory rises while image and graphics resources are active.

## Runtime footprint choices

- The app uses native Rust and Windows APIs; its only direct Cargo dependency is the `windows` crate.
- The MSVC CRT is statically linked. The inspected executable had no VCRUNTIME140, MSVCP or UCRT imports, so a separate VC runtime installer is not required.
- D3D11, Direct2D, DirectWrite, DirectComposition, shell, common dialogs and other Windows system libraries remain dependencies.
- The resident does not keep its editor graphics initialized while idle, and the export worker is created on demand.

No cross-hardware performance benchmark or low-memory qualification is available yet. See [Compatibility](COMPATIBILITY.md).
