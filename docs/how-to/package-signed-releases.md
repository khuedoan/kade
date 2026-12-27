# Package signed releases

Build Kade with your feed URL, Ed25519 public key, and release number. Use that
build to distribute a macOS app, a Linux desktop pair, or a Linux host binary.
The installed package uses its built-in feed and key.

## Prepare the package

1. Choose an HTTPS directory URL with a trailing slash. Use a local absolute
   `file://` directory URL for a test. The feed must work without a login or
   redirects.
2. Use your Ed25519 signing key. Use OpenSSL 3 to extract the raw public key
   as 64 lowercase hexadecimal characters.

   ```sh
   export KADE_RELEASE_KEY="$(openssl pkey -in "$key" -pubout -outform DER |
       tail -c 32 | od -An -v -tx1 | tr -d ' \n')"
   ```

3. Set the feed URL and a positive release number before you build the desktop
   and CLI. Increase the number for each release across all channels. Use the
   same key and feed URL for packages in the same update series.

   ```sh
   export KADE_RELEASE_FEED="$feed_url"
   export KADE_RELEASE_SEQUENCE=42
   ```

### Build on macOS

Select full Xcode and run `just mac` with the same variables. Use a thin app
for the selected architecture. The Mac build and packer check the signed
bundle for the six [Shortcuts actions](../reference/mac-settings.md#shortcuts)
when you use an HTTPS feed. A local `file://` feed accepts a development
bundle with no App Intents metadata.

Complete code signing and notarization before you create the feed record.
On a test Mac, open the finished app. Search for Kade in Shortcuts and
check that all six actions appear. Run the packer on macOS. Use a
directory that contains only the finished `Kade.app` for the packaging input.

### Build on Linux

Use a Linux distribution and architecture that you can test on the target.
Prepare the patched Cargo sources with `nix develop .#cli --command true`
or the same source preparation in [`nix/gpui.nix`](https://github.com/khuedoan/kade/blob/master/nix/gpui.nix).
Build outside the Nix shell with the distribution's compiler, linker, and
libraries. Use the Rust toolchain that Kade specifies.

```sh
cargo build --locked --release -p kade-cli
```

For a host release, use the resulting `kade` executable as the packaging
input. Run `kade --version` and `kade api methods` on a clean target with
no Nix store or build tools. Check that the client supports the same
workspace protocol.

For a desktop pair, also build `kade-desktop`. Use a directory that contains
only `bin`. Put both binaries in `bin` as regular executable files. Test both
on the Linux distribution you support. The desktop still needs Wayland and
the runtime graphics and system libraries for that distribution. Use
`readelf -l` and `ldd` to check the interpreter and library paths. Use
the Nix package's existing update path for a build that needs the Nix store.

## Test installation and rollback

Run `just test-release` on a Mac or Linux build machine. The check creates
a temporary signing key and a local feed. It builds and signs two desktop
packages, selects the second, and restores the first. It checks the desktop
and CLI files at each step. The check leaves your installed apps and your
release feed unchanged.

## Prepare the feed locally

Run the packaging command from the Kade source that you built. Use OpenSSL 3
and Python 3. Set `input` to the prepared package and `version` to the version
printed by its `kade --version` command. Set `feed_dir` to an existing local
staging directory. Keep the private key outside this directory and the package.

```sh
bash crates/release/pack.sh "$feed_dir" "$KADE_RELEASE_FEED" stable \
    macos-desktop-aarch64 "$KADE_RELEASE_SEQUENCE" "$version" "$input" "$key"
```

Choose `stable`, `preview`, or `snapshot`. For the target, use
`macos-desktop`, `linux-desktop`, or `linux-host` followed by `-aarch64`
or `-x86_64`.

The command creates the artifact and signs its metadata. It writes the signed
record under `releases/NUMBER` and under the channel name. It updates the
channel file after the artifact and release record are ready. Run the command
for each target in the release.

For a live feed, make the artifact and immutable release record available
before you update the channel file. Keep each distributed desktop seed's
release record available. Kade needs that record during the first confirmed
update to save the original pair for offline rollback. Keep the original
download package for new installations. The packaging command writes local
files.

Start with a temporary feed and a new test key. Create an Ed25519 key with
`openssl genpkey -algorithm ED25519 -out "$key"` inside a private test
directory. Test a check, a confirmed install, and a rollback. Change a byte in
a copy of the artifact to test the rejection path. On a disposable Linux
account, use the [signed SSH install](../reference/host-setup.md#install-a-signed-release-over-ssh)
to test a fresh install and an upgrade with a newer signed executable.
