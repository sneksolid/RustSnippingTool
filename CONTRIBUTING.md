# Contributing

Thanks for helping improve NativeSnippingTool. The project is a native Rust/Win32 application; changes should preserve its lightweight design and Windows 10 x64 baseline.

## Development setup

- Windows 10 x64 22H2 or newer for native runtime testing.
- Rust stable with the MSVC x64 target.
- Windows SDK and Visual Studio Build Tools needed by the `windows` crate and resource compiler.

Clone and verify the source:

```powershell
git clone https://github.com/sneksolid/RustSnippingTool.git
cd RustSnippingTool
cargo fmt --check
cargo check --all-targets
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

Some capture and graphics tests need an interactive Windows desktop. Report when a test was skipped or could not access desktop APIs; do not mark it as passed based only on a successful compile.

## Changes and pull requests

1. Search existing docs and code before changing established architecture.
2. Keep changes focused and add tests for logic that can be tested without desktop access.
3. Run the checks above and describe exact results in the pull request.
4. For Windows UI or hardware changes, state the Windows build, GPU/driver, display and DPI setup used.
5. Do not commit `target/`, local release packages, experimental builds, diagnostics, screenshots containing personal information, or credentials.
6. Explain user-visible behavior, compatibility effects and known test limitations.

## Bug reports

Include the application version, Windows build, expected and actual results, minimal reproduction steps and a sanitized error. For graphics issues, include GPU and driver. Review screenshots and logs before sharing because they can contain screen content or paths.

Security reports should follow [SECURITY.md](SECURITY.md) rather than being filed publicly.
