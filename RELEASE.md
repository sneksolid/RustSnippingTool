# Release record

## v0.1.0 — Initial Public Pre-release

Release artifacts are attached to the GitHub `v0.1.0` pre-release, tagged at commit `9e0a4d037c8e11422bcd8403b2be929539f23ada` (also the commit built and tested by [Windows CI run 52186443125](https://github.com/sneksolid/RustSnippingTool/actions/runs/52186443125), which passed all jobs):

- `snipping-tool.exe` — standalone x64 Windows executable, **718,848 bytes**.
- `snipping-tool-0.1.0-windows-x64.zip` — portable package, **336,628 bytes**, containing flat entries `snipping-tool.exe`, `snipping-tool.exe.sha256`, `README.md` (offline quick start) and `RELEASE_NOTES.md`.
- `SHA256SUMS.txt` — hashes for the portable ZIP and its EXE entry.

The candidate executable SHA-256 is `4A4FAF82077BDC1B544E50886FC7DC216C368243C7828D4DD9EF24B4C8A542D1`. The portable ZIP SHA-256 is `B0F74B4A1A6A15E87193FB5E41F943782CF407296689673A7C04B2416FAB5D06`. The executable in the ZIP is byte-for-byte identical to the standalone executable.

All three assets were downloaded back from GitHub after publication and verified: both manifest hashes match the downloaded files, and the ZIP's `snipping-tool.exe` matches the standalone executable byte for byte. Note that `SHA256SUMS.txt` uses CRLF line endings and writes the EXE entry as `snipping-tool-0.1.0-windows-x64/snipping-tool.exe` (a packaging path, not a directory in the flat ZIP). For flat downloads, use the PowerShell verification script in [Installation](docs/INSTALLATION.md) rather than an unadjusted `sha256sum -c`.

This is an unsigned, early pre-release. It was built and launched on one Windows 10 Pro x64 19045.7850 host with an RTX 5060 and a 2560×1440 display at 120 DPI. Automated tests passed (69 passed, 5 ignored). Some exact-candidate UI workflows and most hardware configurations remain unverified; see [Compatibility](docs/COMPATIBILITY.md) and [Release notes](RELEASE_NOTES.md).
