//! Embeds `assets/logo.ico` as the executable's Win32 icon resource (ID 1).
//!
//! Windows uses the executable's RT_GROUP_ICON/RT_ICON resources for the window
//! title bar, taskbar button, Explorer thumbnail, and default shortcut icon, so
//! embedding it here makes the icon appear both for the standalone release exe
//! and for everything the installer creates from it.

use std::{
    env,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/logo.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon = manifest_dir.join("assets").join("logo.ico");
    assert!(icon.is_file(), "application icon missing: {}", icon.display());

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rc_file = out_dir.join("app_icon.rc");
    // rc.exe interprets backslashes in .rc string literals as C escape sequences.
    let icon_path = icon.to_string_lossy().replace('\\', "/");
    fs::write(&rc_file, format!("1 ICON \"{icon_path}\"\n")).expect("writing icon .rc failed");

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();

    match target_env.as_str() {
        "msvc" => {
            let rc = find_tool("rc.exe", &target_arch)
                .expect("rc.exe not found (install the Windows SDK or add it to PATH)");
            let res_file = out_dir.join("app_icon.res");
            let status = Command::new(&rc)
                .arg("/nologo")
                .arg("/fo")
                .arg(&res_file)
                .arg(&rc_file)
                .status()
                .unwrap_or_else(|e| panic!("failed to run {}: {e}", rc.display()));
            assert!(status.success(), "rc.exe failed to compile the icon resource");
            // MSVC's link.exe accepts .res files as linker input.
            println!("cargo:rustc-link-arg={}", res_file.display());
        }
        "gnu" => {
            let windres = find_tool("windres.exe", &target_arch)
                .expect("windres.exe not found (add MinGW/bin to PATH)");
            let obj_file = out_dir.join("app_icon.o");
            let status = Command::new(&windres)
                .arg("--input-format=rc")
                .arg("--output-format=coff")
                .arg(&rc_file)
                .arg("-o")
                .arg(&obj_file)
                .status()
                .unwrap_or_else(|e| panic!("failed to run {}: {e}", windres.display()));
            assert!(status.success(), "windres.exe failed to compile the icon resource");
            println!("cargo:rustc-link-arg={}", obj_file.display());
        }
        other => println!("cargo:warning=icon embedding is not configured for target env '{other}'"),
    }
}

/// Look up a tool on PATH first, then in the Windows SDK / MinGW install folders.
fn find_tool(name: &str, target_arch: &str) -> Option<PathBuf> {
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let sdk_arch = match target_arch {
        "x86_64" => "x64",
        "x86" => "x86",
        "aarch64" => "arm64",
        other => other,
    };
    let mut kit_bases = Vec::new();
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(root) = env::var_os(var) {
            kit_bases.push(Path::new(&root).join("Windows Kits").join("10").join("bin"));
        }
    }
    for base in kit_bases {
        let Ok(entries) = fs::read_dir(&base) else { continue };
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.split('.').all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())))
            })
            .collect();
        versions.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
        for version in versions {
            let candidate = version.join(sdk_arch).join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
