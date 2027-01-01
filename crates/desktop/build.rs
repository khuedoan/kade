//! Embed the application identity in a standalone macOS executable.

use std::path::PathBuf;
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
    }
    Ok(())
}
