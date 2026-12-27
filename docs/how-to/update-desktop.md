# Update the desktop and CLI

Use **Check for updates** in the command palette. On macOS, you can also use
**Kade > Check for Updates**.

## Use a signed release package

Open **Check for updates**. Choose a channel and select **Check now**. Review
and confirm the signed release that you want to install. The package has its distributor's
feed and verification key. You do not need Nix, Xcode, or a local catalog to
install these updates.

Kade verifies the channel again before it installs the reviewed release. It
checks the artifact and keeps the desktop and CLI together. The first
confirmed update also checks and saves the original pair. Keep the original
launcher and use it to reopen Kade. Use **Restore previous release** to select
the saved pair while offline. Kade verifies the saved files before it switches.

Distributors can [package a signed release](package-signed-releases.md).

## Enable source updates

If you use the Linux Nix package or the Apple silicon app built with
`just mac`, select **Enable updates**. Check the repository and the directory
in the confirmation dialog. Only enable updates if you trust the Kade project
to run build commands with your account. Kade checks the selected channel once
after setup. Daily checks are off by default.

Kade needs Nix with flakes enabled. On macOS it also needs Xcode with the
Metal toolchain. On Linux it needs a system Nix store. Use a package built
from a clean Git checkout with a full commit ID. If the window shows
**Installation guide**, update both programs with the
[original installation method](../reference/installation.md).

The project channels use `https://github.com/khuedoan/kade.git`.
**Stable** follows `master` and **Preview** follows `dev`. The project has no
**Snapshot** branch. Use the manual setup below to select your own branches
or tags.

Kade keeps the original package in place. It stores the selected desktop
and CLI under `$XDG_STATE_HOME/kade/updates/COMMIT`. The default state
directory is `$HOME/.local/state`. Here `COMMIT` is the original package's
full commit ID. Keep that package and use its usual launcher. Select
**Copy CLI path** to get a path that follows installs and rollbacks.
A separate `kade` on your shell's search path stays at its original version.

## Check and switch releases

1. Choose a configured channel.
2. Select **Check now**. To check at startup and every 24 hours while Kade is
   open, turn on **Daily checks**. These checks show a system notification when
   a release is available. The default is off.
3. Select **Install update** when a release is available. Review the exact
   source and commit ID, the signed release details, or the package from your
   administrator. Confirm only
   the change you want. A Mac channel can offer an older commit. A Linux
   personal channel offers commits with a later commit time.
4. Quit Kade and reopen it with the same launcher. Use the CLI from that
   installation to run the matching version.
5. To restore the previous pair, select **Restore previous release**. Review
   the release and confirm the change. Quit Kade and reopen it.

A check cannot switch the installed pair. Kade switches both programs for the
next launch. The running host keeps its current version. Follow the
[local host restart procedure](../reference/session-restore.md#update-the-local-server)
if the new CLI needs a host restart.

If you restart the previous host, it can open the latest version 7 layout.
It keeps your session and tab changes. Local tunnels stay inactive until you
start a host with [tunnel restore](../reference/session-restore.md) again.
If you delete a session, its tunnels do not return.

If a selected release cannot start, quit Kade and open the original package
with `KADE_UPDATE_BYPASS=1`.

- For a signed Linux pair, run
  `KADE_UPDATE_BYPASS=1 /path/to/kade/bin/kade-desktop`.
- For a Linux Nix package, run `KADE_UPDATE_BYPASS=1 nix run .#desktop`
  from the original checkout.
- On macOS run `KADE_UPDATE_BYPASS=1 /path/to/Kade.app/Contents/MacOS/Kade`.

Open **Check for updates** and restore the previous release. For a damaged
installation, use the [manual recovery steps](#recover-a-release-that-fails-to-start).

## Set up personal channels on macOS

Use an Apple silicon Mac, a trusted Git repository, and a commit that includes
the Mac updater. Install Xcode with its Metal toolchain. Keep Nix with flakes
enabled. Kade uses the project's Nix tools to run `just`.
Use an HTTPS URL that Git can read without signing in, or an absolute
`file://` URL for a local Git repository.

Choose the full commit ID for the first release. Replace `revision` in the
example with that ID. Use a new directory for `install_dir`.

```sh
repository=https://github.com/khuedoan/kade.git
revision=REPLACE_WITH_FULL_COMMIT_ID
install_dir="$HOME/Library/Application Support/Kade/personal"

(
  set -eu
  umask 077
  test "${#revision}" -eq 40
  case "$revision" in *[!0123456789abcdef]*) exit 1 ;; esac
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  git clone --no-checkout -- "$repository" "$work/source"
  cd "$work/source"
  git checkout --detach "$revision"
  test "$(git rev-parse HEAD)" = "$revision"
  CARGO_TARGET_DIR="$work/target" nix develop .#tools --command just mac

  mkdir -p "$(dirname "$install_dir")"
  mkdir "$install_dir"
  install_dir="$(realpath "$install_dir")"
  generation="$install_dir/generations/initial"
  mkdir -p "$generation/bundle"
  /usr/bin/ditto "$work/target/release/Kade.app" "$generation/bundle/Kade.app"
  printf '%s\n' "$revision" > "$generation/bundle/revision"
  ln -s "$generation/bundle" "$generation/release"
  ln -s "$generation" "$install_dir/current"
)
```

Create `channels.json` in the installation directory. Give it mode `0600`.
Use the same repository URL. Use short branch names, full branch refs, or full
tag refs. Omit channels that you do not use.

```json
{
  "repository": "https://github.com/khuedoan/kade.git",
  "stable": "master",
  "preview": "dev"
}
```

Quit Kade and use this launcher. If you installed Nix outside the standard
profiles, include it in `PATH`.

```sh
install_dir="$(realpath "$HOME/Library/Application Support/Kade/personal")"
release="$(readlink "$install_dir/current/release")"
/usr/bin/open --env "KADE_UPDATE_INSTALLATION=$install_dir" --env "PATH=$PATH" \
  "$release/Kade.app"
"$install_dir/current/release/Kade.app/Contents/Helpers/kade" --version
```

Select **Check now** to read the selected Git ref. Any commit that differs
from the installed commit can be an update. To change the release, review
the repository URL, ref, and full commit ID. Approve only code that you trust
to run with your account's permissions.

After you approve, Kade checks the ref again and builds only the approved
commit with `just mac`. The build can take time and disk space. Keep the
generation directories. **Restore previous release** uses the saved app
bundle and CLI without a network connection or a build.

## Set up personal channels on Linux

Use this procedure with the Linux Nix desktop package on x86-64 or ARM64.
You need Nix with access to a root-owned `/nix/store` and a Git repository
that you trust to build Kade. Use a revision that contains the personal
updater. You do not need a system update catalog.

Choose a trusted repository and the full commit ID for the first release.
The commit must exist in the same repository as the channel branches.
Set `repository` and `revision` in the following commands.

```sh
repository=https://github.com/khuedoan/kade.git
revision=REPLACE_WITH_FULL_COMMIT_ID
install_dir="${XDG_DATA_HOME:-$HOME/.local/share}/kade-personal"
```

In the following command, use a new directory for `install_dir`. Choose a
different directory if it already exists.

```sh
(
  set -eu
  umask 077
  mkdir -p "$(dirname "$install_dir")"
  mkdir "$install_dir"
  install_dir="$(realpath "$install_dir")"
  initial="$install_dir/generations/initial"
  mkdir -p "$initial"

  NIX_DATA_HOME="$install_dir/nix-setup" \
    nix --extra-experimental-features 'nix-command flakes' \
      --option accept-flake-config false \
      --option allow-import-from-derivation false \
      --option require-sigs true \
      build --no-update-lock-file --no-use-registries \
      --out-link "$initial/release" "git+$repository?allRefs=1&rev=$revision#desktop"
  ln -s "$initial" "$install_dir/current"
)
```

Create `channels.json` in the installation directory. Give the file mode
`0600`. Set `repository` to the same HTTPS Git URL. You can also use an absolute
`file://` URL for a local Git repository. Use branch names such as `master` or
full Git refs such as `refs/tags/v1.0.0`. Omit channels that you do not use.

```json
{
  "repository": "https://github.com/khuedoan/kade.git",
  "stable": "master",
  "preview": "dev"
}
```

Launch the desktop and CLI with these paths. Keep `nix` on your `PATH`.
Launch with the personal installation variable each time.

```sh
install_dir="$(realpath "${XDG_DATA_HOME:-$HOME/.local/share}/kade-personal")"
env KADE_UPDATE_INSTALLATION="$install_dir" \
  "$install_dir/current/release/bin/kade-desktop"
"$install_dir/current/release/bin/kade" --version
```

Select **Check now** to resolve the selected channel through Nix. Kade uses
Git commit time to compare revisions. Only a later commit time gives an update
offer. Kade shows the repository, the full commit ID, and the exact Nix output
path for review. If the channel changes before installation, check it again.

Nix uses the flake lock file and the store's configured trust policy. A check
can fetch source and evaluate the output path. Nix builds the package after
you confirm if the package is missing from the store. The build can take time.
Personal rollback uses local files. Keep the generation directories. Nix uses
them to retain the current and previous builds, including builds you restore.

For a development checkout, [rebuild both programs](../reference/installation.md).

## Prepare a managed installation

Each check reads a local catalog. A channel can point to an older build.

Create a catalog at an absolute path such as `/etc/kade-updates`. The
root account must own the catalog and its parent directories. Grant other
accounts read and traverse access. Keep write access for root.
Use symbolic links named `stable`, `preview`, and `snapshot`. Give each link
a canonical absolute target without symbolic links in its path.
A channel can be absent.

- On Linux, point each channel at a realized `.#desktop` package from a
  trusted checkout. Use the exact path in a root-owned Nix store. Keep the
  current and previous outputs reachable through Nix garbage collection roots.
  The desktop package includes the matching CLI.
- On macOS, put each build in `releases/BUILD_ID/Kade.app` under the catalog.
  Use a unique build ID, such as its source revision. Copy the whole bundle
  made by `just mac`. Give root ownership and write access.
  Point the channel at `releases/BUILD_ID`. Keep old builds available for
  rollback. Publish a new directory for each build.

Create a private installation directory for the desktop account. In the
following example, `release` is the absolute target of the initial channel.

```sh
catalog=/etc/kade-updates
release="$(readlink "$catalog/stable")"
install_dir="$HOME/.local/share/kade-managed"
mkdir -m 700 "$install_dir"
mkdir -m 700 "$install_dir/generations"
mkdir -m 700 "$install_dir/generations/initial"
ln -s "$release" "$install_dir/generations/initial/release"
ln -s "$install_dir/generations/initial" "$install_dir/current"
```

Use the canonical absolute path for `install_dir`. Run these commands from the
desktop account. On Linux, use this launcher and CLI.

```sh
env KADE_UPDATE_CATALOG="$catalog" KADE_UPDATE_INSTALLATION="$install_dir" \
  "$install_dir/current/release/bin/kade-desktop"
"$install_dir/current/release/bin/kade" --version
```

On macOS, read the selected release path before you open the bundle. The
app uses the CLI from that release until you quit.

```sh
release="$(readlink "$install_dir/current/release")"
open --env "KADE_UPDATE_CATALOG=$catalog" \
  --env "KADE_UPDATE_INSTALLATION=$install_dir" \
  "$release/Kade.app"
"$install_dir/current/release/Kade.app/Contents/Helpers/kade" --version
```

## Recover a release that fails to start

If the selected release fails to start, quit all Kade desktop processes.
Read the previous release from the installation directory.

```sh
release="$(readlink "$install_dir/current/previous")"
```

Continue only if the command gives you the absolute path to the previous pair.
Create a generation for that release. Stage a replacement link in the private
installation.

```sh
generation="$(mktemp -d "$install_dir/generations/recovery.XXXXXX")"
ln -s "$release" "$generation/release"
stage="$(mktemp -d "$install_dir/.recovery.XXXXXX")"
ln -s "$generation" "$stage/current"
```

On Linux, replace the current link with `mv -Tf "$stage/current" "$install_dir/current"`.
On macOS, use `/bin/mv -hf "$stage/current" "$install_dir/current"`.
Remove the empty staging directory with `rmdir "$stage"`.
Open Kade with the same launcher.
