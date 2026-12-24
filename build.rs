use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=res");
    println!("cargo:rerun-if-changed=ui/index.html");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") {
        // MSVC: built without resources (the tray icon will be blank); use the gnu target.
        return;
    }
    // MinGW: windres compiles the icon, manifest and version info.
    let out = std::env::var("OUT_DIR").unwrap() + "/res.o";
    let tool = std::env::var("WINDRES").unwrap_or_else(|_| "x86_64-w64-mingw32-windres".into());
    let ok = Command::new(tool)
        .args(["--include-dir", "res", "res/app.rc", "-O", "coff", "-o", &out])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    assert!(ok, "windres failed");
    println!("cargo:rustc-link-arg-bins={out}");
}
