use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/app.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set by Cargo"));
    let res_path = out_dir.join("app.res");
    let rc_path = PathBuf::from("assets/app.rc");

    let output = Command::new("rc.exe")
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .output()
        .expect(
            "failed to invoke rc.exe; run Cargo inside a Visual Studio developer environment (VsDevCmd.bat)",
        );

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        panic!(
            "rc.exe failed with status {}\nstdout:\n{}\nstderr:\n{}",
            output.status, stdout, stderr
        );
    }

    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}
