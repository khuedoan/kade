//! Keep the macOS executable free of libraries that only exist in a Nix store.

use std::env;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // The Nix compiler wrapper also links libraries that kade does not use.
        println!("cargo::rustc-link-arg-bin=kade=-Wl,-dead_strip_dylibs");
    }
}
