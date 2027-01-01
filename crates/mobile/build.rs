//! Compile native iOS bindings for the iPhone executable.
use std::env;
use std::error::Error;
use std::path::PathBuf;
use std::process::Command;

fn main() -> Result<(), Box<dyn Error>> {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("ios") {
        return Ok(());
    }
    let simulator = env::var("TARGET")?.ends_with("-sim");
    let (sdk, target) = if simulator {
        ("iphonesimulator", "arm64-apple-ios17.0-simulator")
    } else {
        ("iphoneos", "arm64-apple-ios17.0")
    };
    let xcrun = || {
        let mut command = Command::new("/usr/bin/xcrun");
        command.args(["--sdk", sdk]).env_remove("SDKROOT");
        command
    };
    let path = xcrun().arg("--show-sdk-path").output()?;
    assert!(path.status.success(), "Locate the iOS SDK");
    let path = String::from_utf8(path.stdout)?;
    let path = path.trim();
    println!("cargo:rerun-if-changed={path}/SDKSettings.json");
    let sources = ["ios/Keyboard.swift", "ios/Camera.swift"];
    for source in sources.into_iter().chain(["ios/Kade.h"]) {
        println!("cargo:rerun-if-changed={source}");
    }
    let object =
        PathBuf::from(env::var_os("OUT_DIR").ok_or("Cargo did not set OUT_DIR")?).join("Kade.o");
    let status = xcrun()
        .args(["swiftc", "-sdk", path, "-target", target, "-O"])
        .args(["-whole-module-optimization", "-parse-as-library"])
        .args(["-import-objc-header", "ios/Kade.h", "-emit-object"])
        .args(sources)
        .arg("-o")
        .arg(&object)
        .status()?;
    assert!(status.success(), "Compile native iOS bindings");
    println!("cargo:rustc-link-arg-bin=kade-mobile={}", object.display());
    println!("cargo:rustc-link-arg-bin=kade-mobile=-L{path}/usr/lib/swift");
    println!("cargo:rustc-link-arg-bin=kade-mobile=-Wl,-rpath,/usr/lib/swift");
    Ok(())
}
