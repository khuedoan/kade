# Install Kade

You will open a local terminal and use the command line to find the same shell.
The desktop and the command-line program must come from the same build.

## Get the programs

On Linux or an Apple silicon Mac, install Nix with flakes enabled.
On macOS, install Xcode and its Metal toolchain.
Open a terminal and run these commands.

```sh
git clone --branch dev https://github.com/khuedoan/kade.git
cd kade
nix develop .#desktop
cargo build --locked -p kade-cli -p kade-desktop
```

The build puts `kade` and `kade-desktop` together in `target/debug`.
On Linux, start the desktop in a Wayland session.

```sh
target/debug/kade-desktop
```

For the macOS app bundle, see [Desktop builds](../reference/installation.md).

## Find the shell

The desktop opens a terminal. It starts a local host if you need one.
In that terminal, run the command for your shell.

```sh
printf '%s\n' "$KADE_TERMINAL"
```

In PowerShell, run `$env:KADE_TERMINAL`.
You should see a terminal name. A new workspace starts with `main`.

Open another terminal in the checkout. Run `target/debug/kade terminals`.
Find that name in the first column. The row shows the process ID and the number of attached viewers.

Next, [create a split](first-workspace.md) or [change the font size](configuration.md).
