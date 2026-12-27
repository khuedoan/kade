# Host setup

[Build both programs](installation.md) for Linux or macOS. Keep the executables in the same directory. The desktop starts the local host when needed. To start it yourself, run this command.

```sh
kade host
```

Use `kade server start` to start the local host in the background. A second start reuses the running host. The detached host writes diagnostics to `host.log` in the private workspace directory.

In a second shell, run `kade-desktop --local` to attach to the same [workspace socket](configuration.md#file-locations). The host keeps the shells running when you close the desktop.

From a development checkout, use `target/debug/kade` and `target/debug/kade-desktop`. On Linux, you can also run `nix run .#cli -- host` and `nix run .#desktop -- --local` from the repository root.

Run `kade server check` to check the connection. Use [host diagnostics](api.md#host-diagnostics) to inspect the host version and recent commands.

Run a command in a hosted terminal with `kade run -- COMMAND`. The CLI prints the terminal handle. Use `kade wait ID` to wait for its exit status or [wait for a window or session](cli.md#wait-for-a-block-window-or-session). Use `kade run --wait -- COMMAND` to wait in the same call. The host retains the last 32 completed jobs until it restarts.

Use `kade capture ID` to read the terminal output as text. For a live block, add [`--to-cursor`](cli.md#capture-up-to-the-cursor) to stop before the cursor.

Use `kade send NAME TEXT` to write literal input to a running terminal. Include a carriage return to submit a command. Use `kade api watch` to read the initial workspace and subsequent revisions as one JSON object per line.

Use `kade send-key NAME KEY` to send a named key in the terminal's current keyboard mode. For example, use `kade send-key main ctrl+c` to send Ctrl+C. Add `--action repeat` or `--action release` to send a different key event.

In the standard terminal mode, Ctrl+I sends Tab, Ctrl+M sends Return, Ctrl+[ sends Escape, and Ctrl+@ sends a NUL byte. On a US keyboard, press Ctrl+Shift+2 for Ctrl+@. If the program requests an extended keyboard protocol, Kade uses that protocol for these keys.

On first start, `kade host` opens the `main` shell in a window in an automatically named session. To start with a detached shell, use `kade host --bare`. A host that restores a saved workspace uses the saved layout.

Run `kade server stop` to save the workspace and end its processes. Use `kade server stop --if-idle` to refuse the stop while the host has work or connected clients. Both commands use the local workspace socket selected by `KADE_SOCKET` or the [default socket](configuration.md#file-locations). Stop requests use a private channel on the same computer.

If the host cannot save the workspace, it stays up. A stop or desktop restart can fail while another save is in progress or the database is locked. Wait for the write to finish and try again. The host does not queue a failed stop.

## Start the workspace at boot or sign-in

Run `kade server install` to set up the default workspace for this account. The service uses the current `kade` executable, so keep that executable at the same path.

| Platform | Startup |
| --- | --- |
| Linux with systemd | Enables a user unit and tries to enable account lingering for startup at boot. Use `--user` to skip changing the lingering setting. Without lingering, the service starts at sign-in. |
| macOS | Registers and starts a LaunchAgent in the signed-in user's graphical session. |

Run `kade server uninstall` to stop the installed service and remove its startup configuration. On Linux, it leaves account lingering as configured.

### Read the install result in a script

Add `--json` to print one result on standard output. For SSH setup, add
`--yes` when the script has approval to perform all the requested steps.

```sh
kade server install ssh://user@host --user --yes --json
```

Use `status` to check the result. `installed` has exit status zero.
`refused` and `failed` have a nonzero exit status and include a `stage`
and a `code`. For example, `confirmation_required` means that Kade could
not ask for approval. The `completed` list records steps that passed before
the command stopped. If `install_startup` is in the list and
`enable_publisher` failed, the startup setup succeeded. A failed step can
leave changes on the host. Use the stage to find the step to check before
you repeat the command.

An SSH failure can include a `reason`. For example, `remote_storage_full`
means that the host ran out of storage. `systemctl_missing` means that
the host cannot find `systemctl`. Kade prints a fixed message for each known
reason when you use `--json`.

The result also contains `target`, `manager`, `method`,
`startup_requested`, and `warnings`. `saved_label` appears when Kade
successfully saves the host. On Linux, `account_lingering_unavailable` means
that startup setup succeeded but Kade could not enable lingering. Over SSH,
`remote_account_lingering_unverified` means that Kade could not verify
lingering in the boot setup. If you use `--user` on Linux, Kade keeps the
existing lingering setting.

The JSON result excludes credentials, the SSH URI, and remote command
output. When Kade identifies a cause for an SSH failure, the result includes
a `reason` such as `missing_executable`, `service_must_stop`, or
`ssh_connection_refused`. Use `stage` and `code` when `reason` is absent.
Read the diagnosis on standard error. Kade uses fixed messages for recognized
remote causes and reports local causes such as an invalid Linux executable.
Interactive approval prompts include the details you need to review. Help
and command line syntax errors use the usual text format.

### Install a signed release over SSH

If your Kade package has a signed release feed, select a channel.

```sh
kade server install ssh://user@host --channel stable
```

The host needs SSH access and an active systemd user manager. Kade asks
before it checks the host's architecture and installed release. Review the
signed release details, then approve the download and the installation.
Kade verifies the release with the package's public key and checks the
workspace protocol. The host checks the uploaded executable before it
starts the user service. Add `--user` to skip changes to account lingering.

Repeat the command to install a newer release from the channel. Before you
change releases, save your work and stop the Kade service on the host.

```sh
systemctl --user stop kade-workspace.service
```

If you started the workspace separately, stop it with
`kade server stop --if-idle`. Kade refuses to replace the executable while
the service or workspace is active.

Kade uses the signed record saved on the host to verify the current
executable. It saves a private backup before replacement and prints the
backup path. If service setup fails, correct the problem and repeat
the channel install.

For an upload that has no signed record, use the explicit replacement
procedure below. Repeat the channel command with the installed release
to save its signed record. This step requires a release with signed host
upgrade support. See [Package signed releases](../how-to/package-signed-releases.md)
for the distributor procedure.

### Install a local executable over SSH

To set up startup on a Linux host without Kade, supply a trusted Linux Kade executable from your computer. Use an x86-64 or ARM64 build that runs on the host and matches the client version and workspace protocol. The host must have an active systemd user manager.

```sh
kade server install ssh://user@host --binary ./kade-linux
```

Kade checks the transferred bytes, version, and workspace protocol before it
installs the file at `~/.kade-ssh/kade`. The user service starts Kade at that
path. Use the same executable to repeat the upload. If service setup fails, run
the install command again. Kade keeps the verified executable for the next attempt.

If `kade` is already on the SSH user's `PATH`, omit `--binary`. When an uploaded executable exists, Kade uses it for service setup and removal.

```sh
kade server install ssh://user@host
kade server uninstall ssh://user@host
```

Kade shows the SSH destination and asks for confirmation before each remote step.
Add `--yes` to confirm all steps. Each remote step runs as the SSH user.
Uninstall stops and removes Kade's workspace and publisher services. It keeps
the uploaded executable, the host key, and the device grants.

### Save an SSH host by label

Add `--label LABEL` to any SSH install command to also connect and save the host.
For example, install a signed release and save the host as `Studio`.

```sh
kade server install ssh://user@host --channel stable --label Studio
kade --server Studio session list
```

After workspace setup, approve publisher startup and persistent workspace
access for this device. The publisher starts with the workspace and uses the
host's saved device grants. It uses Iroh public discovery and keeps the same
UDP port across restarts. Stop any publisher that you started separately before
you enable the publisher service.

Kade checks workspace access before it saves the host key, label, and current
network addresses for your account on this computer. The label appears in
`kade hosts list` and in the desktop's saved machines. Use the label to
reconnect after Linux starts the workspace again. Kade uses the saved device
grant and contacts the publisher over Iroh. With account lingering, the
workspace starts at boot. Without lingering, the workspace starts at sign-in.

If you decline publisher startup and pairing, the workspace service stays
active. If setup fails, run `kade server install ssh://user@host --label Studio`
again to use the installed executable. Include `--user` again if your original
command used it. To remove a device grant, run `kade peer revoke DEVICE_ID`
on the host. A restart keeps that device revoked.

### Allow named uploads on an SSH host

The managed publisher starts without named upload grants. To add grants,
create the directories on the host as the SSH user. Use absolute paths on the
host that meet the [write grant requirements](remote-access.md#copy-files-between-machines).

```sh
kade server install ssh://user@host --label Studio --write-dir /home/user/incoming
kade cp report.txt Studio:/home/user/incoming/
```

Approve the directory list when Kade asks for publisher and device access.
Each device that the publisher authorizes can upload to the granted directories.
Repeat `--write-dir` for each directory. Use `--write-tree DIR` to include
existing owned subdirectories. Use `--write-group-tree DIR` to also include
owned paths writable by a group that the remote account belongs to. See the
[copy rules](remote-access.md#copy-files-between-machines) for the scope of each grant.

The supplied grants replace the previous list. To revoke one grant, supply the full list of directories
that can still receive uploads. To revoke all named upload grants, run this
command.

```sh
kade server install ssh://user@host --label Studio --clear-write-dirs
```

A grant change restarts the publisher. Its device grants and UDP port remain
in use. A setup command without a grant option keeps the list. The list
also persists across restarts and upgrades. Kade checks all directories before
it saves new grants. If a directory later becomes unavailable, the publisher
logs a warning and keeps serving the workspace and the other directories.
Kade checks the directory again on the next upload. Uninstall removes the
publisher and its named upload grants. It leaves uploaded files on the host.

### Replace an uploaded executable

Close or save your work before you stop the workspace. On the host, run
`kade server stop --if-idle`. If Kade was started by the user service, wait for
the service to stop. You can also explicitly stop and remove the user service
with `kade server uninstall ssh://user@host`.

```sh
kade server install ssh://user@host --binary ./kade-linux-new --replace-binary ./kade-linux-old
```

Supply the exact previous upload as `--replace-binary`. The replacement must
match the client version and workspace protocol. Kade refuses to replace the
executable while the workspace or its service is active. If you use `--user`,
Kade leaves account lingering as configured.

Before the replacement, Kade prints the path to a private copy of the previous
executable. If service setup fails, correct the reported problem and repeat the
command. To restore the previous executable, stop the workspace and remove the
service. As the SSH user, move the saved executable back to `~/.kade-ssh/kade`.
Then run `~/.kade-ssh/kade server install` on the host.

## Start a workspace from SSH

Install Kade on the host. On Linux, SSH setup uses the executable at
`~/.kade-ssh/kade` if your SSH install wrote it there. Otherwise, the SSH login
uses `kade` on its `PATH`. On Linux the login needs a private `XDG_RUNTIME_DIR`
that remains available after logout. On systemd hosts, the administrator may
need to enable lingering for this user.

When you enter an SSH destination in [Add a machine → SSH](remote-access.md), the desktop runs `kade peer bootstrap DEVICE_ID` as the SSH user. The command starts or reuses the workspace and its local publisher. The publisher accepts device grants through an owner-only socket in the workspace directory. It saves the device ID and returns its current public address. The desktop closes SSH before it opens the workspace over Iroh.

Use `kade peer devices` to list grants and `kade peer revoke DEVICE_ID` to remove one. Someone with continued SSH access to this account can grant access again. If you installed the publisher service with `--label`, use the saved host after a restart. For a publisher that SSH started on demand, enter the SSH destination again after a restart.

Use one publication method per workspace. If you already run `kade peer serve` with a custom relay, forwarding rules or `--direct-only`, use that publisher's invitation or public address. SSH setup cannot start a second publisher while the manual publisher holds the workspace lock.

## Connect over Iroh

Each authorized device can control the workspace's shells. Start `kade host` on the host. In a second terminal on the host, choose one way to grant access.

| Access | Publisher command | How to connect |
| --- | --- | --- |
| [Owner approval](remote-access.md#pair-a-device-with-owner-approval) | `kade peer serve --pair-confirm` | On the client, run `kade peer pair < invitation.txt > host-key.txt` with the private `kadepair2.` invitation. Compare the eight-digit codes. If they match, enter `accept CODE` in the publisher terminal. |
| Automatic pairing | `kade peer serve --pair-qr` | The publisher displays a QR code and a private `kadepair1.` invitation. The first device to present the invitation gets access without approval. On the client, use `kade-desktop --iroh-stdin < invitation.txt`. |
| Public device ID | `kade peer serve --allow CLIENT_ID` | Get the ID with `kade peer id` on the client. Use the publisher's public key with `kade-desktop --iroh HOST_KEY`. |

Send each invitation through a trusted channel. Save it as a private file named `invitation.txt` on the client. Each invitation expires after five minutes and pairs one device.

For owner approval, keep `kade peer pair` running. After you accept the code, the client answers a new challenge automatically. When the command succeeds, run `kade-desktop --iroh-stdin < host-key.txt` on the client.

Use `kade peer serve --paired` to restart the publisher with saved devices. Run `kade peer devices` to list paired IDs or `kade peer revoke DEVICE_ID` to disconnect a paired device. The shells keep running. For access by ID, repeat `--allow` for each device. To remove that access, restart the publisher without the ID.

On Linux and Apple silicon Macs, `nix develop .#cli --command cargo build --locked -p kade-cli` builds the CLI.

## Discovery and privacy

By default the host publishes a signed mapping from its public key to its current relay through n0's public Iroh lookup service. A client uses DNS and HTTPS to find the route. Anyone with the key can look up the published relay. The lookup service and DNS resolver can observe requests for the key. The client does not publish a record to look up a host. Peers can learn each other's network addresses during direct connection attempts. Kade still checks each device grant before it opens a workspace.

To reconnect on a LAN after the desktop restarts without internet access, use `--direct-only`. For a private relay use `--relay-url https://relay.example.org`. These publishers skip public discovery. Use the address or invitation printed by that publisher. Kade keeps the explicit routes with the host key and skips public lookup for those routes. Entering the bare key instead requests public lookup. A fixed UDP port such as `--port 49153` keeps the direct route stable until the IP changes.

If the default relay is unavailable at startup, Kade can return a direct address. This fallback does not disable later publication. Use an explicit network option to keep a host private.

On Linux and macOS, Kade stores the device key in the [Kade data directory](configuration.md#file-locations) by default. To try Iroh on one computer, give the publisher a separate identity by prefixing its command with `KADE_IDENTITY_FILE="$XDG_RUNTIME_DIR/kade/host-test.key"`.

On a Unix host, add `--ssh-agent` to the host's `kade peer serve` command to accept a forwarded SSH agent. On the client, run `kade peer forward-agent < host-key.txt` with `SSH_AUTH_SOCK` set. In a hosted shell, run `export SSH_AUTH_SOCK="$KADE_SSH_AUTH_SOCK"`. Processes that can access the host socket can make requests to the forwarded agent. Press **Ctrl+C** in the client to remove the host socket and close the forward.

On a Unix host, add `--reverse-socket NAME` to the host's `kade peer serve` command to accept a reverse socket forward. On the client, run `kade peer reverse-socket NAME /path/to/local.sock < host-key.txt`. The publisher listens on `reverse-NAME.sock` in the private workspace directory. The socket closes when the forward stops.

The desktop client shows the host name in the sidebar. Set `KADE_HOST_NAME="Build server"` when you start the workspace host to use a different name.
