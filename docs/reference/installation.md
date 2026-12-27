# Build and open the desktop app

The GPUI app targets Linux and macOS. Local terminals use libghostty-vt with a Unix PTY. On Linux, the desktop app requires Wayland.

For packaged Linux installations, see [Install Kade on Linux](../how-to/install-linux.md).

On Linux or an Apple silicon Mac, install Nix with flakes enabled. Run the commands from the repository root. On macOS, install Xcode with its Metal toolchain first.

On Apple silicon, build and open the Mac app. The app links only to macOS libraries and has an ad hoc signature for local use. Use this build for [desktop notifications](activity.md).

```sh
nix develop .#tools --command just mac
open target/release/Kade.app
```

Run `nix develop .#tools --command just mac-dmg` to make a disk image for
local installation. The image contains the signed app and an Applications
link. If you already have `kade` and `kade-desktop` from the same build, put
them in one directory. Pass that directory to `crates/desktop/bundle-mac.sh`
and then to `crates/desktop/dmg-mac.sh`. Command Line Tools can package the
local app and disk image. Use full Xcode for
[native Shortcuts actions](mac-settings.md#shortcuts).

To use Handoff between Macs, sign both apps with the same Apple Developer Team.
Set `KADE_MAC_SIGN_IDENTITY` before you run the Mac build command.

For a development run, build both binaries in the same directory. The desktop starts the adjacent `kade` program to run local shells.

```sh
nix develop .#desktop
cargo build --locked -p kade-cli -p kade-desktop
target/debug/kade-desktop
```

On Linux, `nix run .#desktop` runs the packaged build. On an Intel Mac, use the native Rust and Xcode tools and run the Cargo command above.

When Nix supplies its build shell, new terminals use the shell set for your account.

To enable updates in a Mac bundle or Linux Nix package built from a clean Git checkout,
open **Check for updates** in the command palette. See
[Update the desktop and CLI](../how-to/update-desktop.md).

Use `kade-desktop --version` and `kade --version` to check the desktop and CLI versions.
