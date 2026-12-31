//! Embed the application identity in a standalone macOS executable.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, io};

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed=Info.plist");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));

        // The Nix compiler wrapper also links libraries the desktop does not use.
        println!("cargo::rustc-link-arg-bin=kade-desktop=-Wl,-dead_strip_dylibs");

        // Cargo can reuse the linker arguments after the source directory moves.
        let plist = out.join("Info.plist");
        fs::copy("Info.plist", &plist)?;
        println!(
            "cargo::rustc-link-arg-bin=kade-desktop=-Wl,-sectcreate,__TEXT,__info_plist,{}",
            plist.display()
        );
        link_shortcuts(&out)?;
    }
    Ok(())
}

fn link_shortcuts(out: &Path) -> io::Result<()> {
    println!("cargo::rerun-if-changed=mac/Shortcuts.swift");
    println!("cargo::rerun-if-env-changed=DEVELOPER_DIR");
    println!("cargo::rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("Cargo target architecture");
    let arch = if arch == "aarch64" { "arm64" } else { &arch };
    let minimum = env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "14.0".into());
    let target = format!("{arch}-apple-macosx{minimum}");
    let has_selected_swift = xcrun(false)
        .args(["--find", "swiftc"])
        .output()?
        .status
        .success();
    let apple = || xcrun(!has_selected_swift);
    let sdk = apple().arg("--show-sdk-path").output()?;
    if !sdk.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&sdk.stderr)));
    }
    let sdk = String::from_utf8_lossy(&sdk.stdout);
    let sdk = sdk.trim();
    println!("cargo::rerun-if-changed={sdk}/SDKSettings.json");
    let object = out.join("Shortcuts.o");
    let status = apple()
        .args([
            "swiftc",
            "-sdk",
            sdk,
            "-target",
            &target,
            "-O",
            "-parse-as-library",
            "-module-name",
            "KadeShortcuts",
            "-emit-object",
            "mac/Shortcuts.swift",
            "-o",
        ])
        .arg(&object)
        .status()?;
    if !status.success() {
        return Err(io::Error::other("Cannot compile the Kade App Intents"));
    }

    println!(
        "cargo::rustc-link-arg-bin=kade-desktop={}",
        object.display()
    );
    println!("cargo::rustc-link-arg-bin=kade-desktop=-L{sdk}/usr/lib/swift");
    println!("cargo::rustc-link-arg-bin=kade-desktop=-F{sdk}/System/Library/Frameworks");
    println!("cargo::rustc-link-arg-bin=kade-desktop=-Wl,-rpath,/usr/lib/swift");
    Ok(())
}

fn xcrun(use_system_developer_dir: bool) -> Command {
    let mut command = Command::new("/usr/bin/xcrun");
    command
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SDKROOT")
        .args(["--sdk", "macosx"]);
    if use_system_developer_dir {
        command.env_remove("DEVELOPER_DIR");
    }
    command
}
