# Release record

## v0.1.0 — Initial Public Pre-release

Release artifacts are attached to the GitHub `v0.1.0` pre-release:

- `snipping-tool.exe` — standalone x64 Windows executable, **718,848 bytes**.
- `snipping-tool-0.1.0-windows-x64.zip` — portable package, **336,628 bytes**.
- `SHA256SUMS.txt` — hashes for both files.

The candidate executable SHA-256 is `4A4FAF82077BDC1B544E50886FC7DC216C368243C7828D4DD9EF24B4C8A542D1`. The corrected ZIP SHA-256 is `B0F74B4A1A6A15E87193FB5E41F943782CF407296689673A7C04B2416FAB5D06`. The executable in the ZIP is byte-for-byte identical to the standalone executable.

This is an unsigned, early pre-release. It was built and launched on one Windows 10 Pro x64 19045.7850 host with an RTX 5060 and a 2560×1440 display at 120 DPI. Automated tests passed (69 passed, 5 ignored). Some exact-candidate UI workflows and most hardware configurations remain unverified; see [Compatibility](docs/COMPATIBILITY.md) and [Release notes](RELEASE_NOTES.md).
