//! Embeds into island.exe:
//! - packaging/island.exe.manifest, which links the exe to its sparse package
//!   identity (needed to read notifications; harmless when not registered);
//! - packaging/app.rc: the app and tray icons and the "Efficiency Bar" name.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let packaging = root.join("packaging");
    let manifest = packaging.join("island.exe.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());

    let rc_file = packaging.join("app.rc");
    for f in ["app.rc", "assets/app.ico", "assets/tray.ico"] {
        println!("cargo:rerun-if-changed={}", packaging.join(f).display());
    }
    let res = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("app.res");
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe (Windows SDK) not found: building without the app icon");
        return;
    };
    let ok = Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg(&rc_file)
        .current_dir(&packaging)
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        println!("cargo:rustc-link-arg-bins={}", res.display());
    } else {
        println!("cargo:warning=rc.exe failed: building without the app icon");
    }
}

/// The resource compiler: on PATH (a developer prompt), else the newest
/// Windows 10/11 SDK's x64 copy.
fn find_rc() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from)?.join(r"Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&kits)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| Path::new(p).join(r"x64\rc.exe").is_file())
        .collect();
    versions.sort_by_key(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.split('.').map(|x| x.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>())
            .unwrap_or_default()
    });
    versions.pop().map(|p| p.join(r"x64\rc.exe"))
}
