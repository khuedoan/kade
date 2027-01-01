# Build and open the desktop app

The GPUI app targets Linux and macOS. Local terminals use libghostty-vt with a Unix PTY. On Linux, the desktop app requires Wayland.

For packaged Linux installations, see [Install Kade on Linux](../how-to/install-linux.md).

On Linux or an Apple silicon Mac, install Nix with flakes enabled. Run the commands from the repository root. On macOS, install Xcode with its Metal toolchain first.

To start Kade from the repository root, run this command.

```sh
nix run .
```

On Apple silicon, this command uses the desktop development shell to build the CLI and desktop in release mode.
On Linux, it runs the packaged desktop. On both platforms, `nix run .#desktop` starts the same app.
To open only the local computer, run `nix run . -- --local`.

For [desktop notifications](activity.md) on Apple silicon, build and open the Mac app bundle.
The app links only to macOS libraries and has an ad hoc signature for local use.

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

On an Intel Mac, use the native Rust and Xcode tools and run the Cargo command above.

When Nix supplies its build shell, new terminals use the shell set for your account.

To enable updates in a Mac bundle or Linux Nix package built from a clean Git checkout,
open **Check for updates** in the command palette. See
[Update the desktop and CLI](../how-to/update-desktop.md).

Use `kade-desktop --version` and `kade --version` to check the desktop and CLI versions.

## Run Kade in the iPhone simulator

On an Apple silicon Mac, select full Xcode with `xcode-select` and install an iOS
simulator runtime. From the repository root, run `just ios sim`. To select a specific
simulator, run `just ios <UDID>`.

The iPhone app uses the same compact layout as a narrow desktop window.
On first launch, enter an invitation code in **Add a machine**. Terminals run
on the paired machine. The iPhone app cannot start a local shell.

## Build Kade for Android

The Android app uses the same compact workspace as the iPhone app. It supports
ARM64 devices with Android 9 or later.

Install Android SDK Platform 36, Build Tools 36.0.0, Platform Tools, and NDK r29.
Set `ANDROID_HOME` to the SDK directory. If the NDK is outside the SDK, set
`ANDROID_NDK_HOME` to its directory. Nix supplies Rust, Kotlin, Java, and Zig.

From the repository root, build the debug APK and install it on a connected
device or emulator.

```sh
just android
"$ANDROID_HOME/platform-tools/adb" install -r target/aarch64-linux-android/debug/Kade.apk
```

Open Kade and [pair the phone](#pair-the-phone).

## Install Kade on your iPhone

Use an Apple silicon Mac with Nix and full Xcode. The iPhone must run iOS 17 or later.

Connect the unlocked iPhone to the Mac. Trust the Mac when prompted. Enable
**Settings → Privacy & Security → Developer Mode** on the phone if required.
From the repository root, run `just ios` to build, sign, install and launch Kade.
Use the same command for updates.

For a free Personal Team, sign in once in **Xcode → Settings → Apple Accounts**.
You can close Xcode after sign-in. The command uses the team from the project,
the Xcode team cache or an Apple Development certificate. If detection fails or
you have multiple teams, set `KADE_IOS_TEAM` to the 10-character team ID.
If multiple iPhones are available, run `just ios <UDID>` with an ID from the output.

### Sign without opening Xcode

If you have an App Store Connect team API key with provisioning access, set
these environment variables in your shell. Keep the private key outside the
repository. Full Xcode must still be installed.

```sh
export KADE_IOS_TEAM="your-team-id"
export KADE_IOS_KEY_PATH="$HOME/.private_keys/AuthKey_XXXXXXXXXX.p8"
export KADE_IOS_KEY_ID="your-key-id"
export KADE_IOS_ISSUER_ID="your-issuer-id"
just ios
```

## Pair the phone

On the desktop, select **Share this machine → Show QR code**. On the phone,
open **Add a machine** and tap the scan icon at the right of the invite field.
Allow camera access and fit the full code inside the preview. Kade connects
when it reads a valid invitation. Tap the **×** in the field to stop scanning.

You can also run `kade peer invite` on the host. Paste the invitation into
**Add a machine** on the phone and tap **Connect**. The invitation permits
shell access. Keep it private.

## Navigate on a phone

Swipe left or right across the header to change tabs. Swipe across the terminal
to change panes. If the tab has only one pane, this gesture changes tabs.
Swipe up or down to scroll the terminal.

Tap the back arrow to see machines, sessions and tabs in the sidebar. On iPhone,
you can also swipe in from the left edge. Tap a tab to open it or tap **×** to
return to the terminal. Tap the title to search for a tab.

Pinch two fingers together to see the tab overview. Tap a preview to open a tab
or spread two fingers to return to the current tab. Each preview shows the last
focused pane. Press and hold a preview to select it. Tap other previews to change
the selection. Clear the last selection to hide the checkboxes.

Tap the keyboard icon below the terminal to show or hide the keyboard.

If the iPhone shows only the shortcut row, close the iPhone window in Xcode’s
Device Hub. While that window controls the phone, iOS can treat the Mac as a
hardware keyboard. Leave Developer Mode on.
