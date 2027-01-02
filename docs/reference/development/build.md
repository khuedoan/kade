# Build and test commands

The flake pins the build tools, Ghostty archives and the GPUI source revision.
Run the Nix commands from the repository root. The Rust shells link `.gpui` to the patched crates in the Nix store. Run `nix develop .#desktop` before using Cargo directly on a fresh checkout.
Update the GPUI commit and archive hash in `nix/gpui.nix` together. The app and benchmarks use the same upstream workspace. Keep Android's `gpui-mobile` pin separate until GPUI includes an Android backend.

Keep changes to upstream files in `nix/gpui/*.patch`. The Apple and Linux directories supply the extra presentation trace modules. On each update, remove fixes that upstream now provides and run the display tests against GPUI's own workspace.

If you use `direnv`, review `.envrc` and run `direnv allow` to enter the default desktop shell automatically.
After a workspace request changes, run `just api-reference`. This updates the required and optional fields in the [operation list](../api.md#operation-list). For a new operation, add a row with its name and reply first. The CLI schema test checks the table.

Run `nix fmt` to format Nix files. Use `just fmt` to format the Rust workspaces and Nix files together.

The `kade-app` package in `crates/app` contains the shared GPUI interface and the platform entry points.

| Command | Result |
| --- | --- |
| `nix run .` | Build and start `kade-desktop` with the matching CLI |
| `just ios` | Build and install Kade on a connected iPhone with Xcode signing |
| `just ios sim` | Build and start Kade in the iOS Simulator |
| `just android` | Build and sign a debug APK for ARM64 with the Android SDK and NDK |

On Linux, use Nix to build the release binaries.

```sh
nix build .#desktop
nix build .#cli
```

The Just recipes use the tools from the Nix development shells. The Rust debug binaries are in `target/debug`. On Linux or Apple silicon macOS, start Docker and run the [Linux end-to-end suite and Lean proofs](verification.md#test-with-docker) from a full Git checkout.

```sh
nix develop .#tools --command just test-portable
```

On Linux, use `just test-e2e` to run directly on a host with unprivileged user and network namespaces, virtual Ethernet pairs, and Linux `netem`. KVM speeds up the virtual machines. You can also run individual checks.

| Command in the Nix tools shell | Coverage |
| --- | --- |
| `just fmt` | Format the Rust workspace, including imports and macro rules |
| `just check` | Check formatting, Clippy, dependencies and workspace rules |
| `just clippy-strict` | Run the [workspace Clippy checks](verification.md#rust-style) on all targets and features |
| `just verify-verus` | Verus proofs of grid and cursor bounds, PTY pixel sizes and tab reservations for Undo |
| `just check-model` | Verus and Lean proofs and replay of pairing, compatibility, restart, session, and tab examples |
| `just test-processes` | CLI, Lua, agent hooks, workspace, desktop configuration, pairing, and compatibility |
| `just test-desktop` | Live desktop input and display on a private Wayland compositor |
| `just test-network` | Direct, relayed, and delayed Iroh connections |
| `just test-nixos` | Two clients on a local socket, separate Linux accounts on three VMs, and two desktops connected to two Iroh hosts on four VMs |
| `just test` | Full Rust suite with the default test selection |

Run `kade tty main` to attach directly to the hosted terminal.

## Physical shortcut events

Nix patches [GPUI e7aeb80](https://github.com/zed-industries/gpui/tree/e7aeb804605e8b220d0213e47617e23a5c258b3b)
so a `KeyDownEvent` can carry a native position and the modifiers before layout
translation. The desktop converts these positions to the evdev codes used in
[shortcut bindings](../terminal-input.md#bind-logical-and-physical-keys).

| Backend | Position source |
| --- | --- |
| macOS | AppKit key code, with the ISO section and grave keys corrected for the keyboard type |
| Wayland | Evdev code on the original press and each repeat |

Before you remove these patches, verify that GPUI provides equivalent data on
each backend. Run `cargo test --locked -p kade-app --features visual-tests --lib -- scene::bounds::shortcuts record_a_position`
in the test shell. On macOS, `just check-display` also sends synthetic AppKit
events to an offscreen window. Run `just test-desktop` on Linux.

## Documentation

The book uses the pinned version of mdBook. The source pages are in `docs/`. The file `docs/SUMMARY.md` sets the chapter order.

| Command from the repository root | Result |
| --- | --- |
| `nix develop .#tools --command just docs` | Builds the book in `docs/book/`. Open `docs/book/index.html`. |
| `nix develop .#tools --command just docs-serve` | Serves a live preview at <http://localhost:3000>. |
