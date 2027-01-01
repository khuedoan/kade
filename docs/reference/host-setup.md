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

Use the service configuration from your package or operating system. Run
`kade host` as the workspace owner. Use the same account, socket and state
directory each time. On NixOS, configure `services.kade.accounts`.

If an earlier Kade version registered a service, save your work and disable
the old service before you enable its replacement. Check the executable path
and restore any publisher access rules. See [Update a workspace host](../how-to/upgrade.md).

## Start a workspace from SSH

Install Kade with the host's package manager. Check that
`ssh user@host kade --version` finds the executable on the SSH user's `PATH`.
On Linux the login needs a private `XDG_RUNTIME_DIR`
that remains available after logout. On systemd hosts, the administrator may
need to enable lingering for this user.

When you enter an SSH destination in [Add a machine → SSH](remote-access.md), the desktop runs `kade peer bootstrap DEVICE_ID` as the SSH user. The command starts or reuses the workspace and its local publisher. The publisher accepts device grants through an owner-only socket in the workspace directory. It saves the device ID and returns its current public address. The desktop closes SSH before it opens the workspace over Iroh.

Use `kade peer devices` to list grants and `kade peer revoke DEVICE_ID` to remove one. Someone with continued SSH access to this account can grant access again. For a publisher that SSH started on demand, enter the SSH destination again after a restart.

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
