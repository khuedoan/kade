# Remote access

Choose **Add a machine** → **SSH** in the command palette. Enter an SSH alias, `user@host`, or `ssh://user@host:port` and press **Enter**. For a [pairing invitation or host public key](host-setup.md#connect-over-iroh), choose **Invite code**.

SSH setup needs OpenSSH on this computer and [Kade on the host](host-setup.md#start-a-workspace-from-ssh). It grants this device persistent access to the remote workspace, including its shells. Kade uses your SSH configuration and local agent. On macOS and Linux, answer SSH questions in the palette. Check a new host's fingerprint with its owner before accepting it. Press **Esc** to cancel. Cancellation cannot undo a grant the host has already saved.

Kade closes SSH after setup. It saves the host public key, name and current IP addresses on this device. You can reconnect on the same network when public discovery is unavailable. If the address changes, Kade can use [Iroh discovery](host-setup.md#discovery-and-privacy). The shared host list omits the SSH addresses. Choose **Copy host public key** to copy the current host's ID. A public key alone cannot grant access.

Set `RUST_LOG=kade_client::connection::connect=debug` before you start the desktop to log setup and terminal verification times. The log excludes invitation codes, keys and host names. These times exclude camera scanning and the first terminal frame.

Choose **Share this machine** to start or reuse a workspace publisher. A paired device can view and control your local Kade terminals, even if a remote terminal was active when you created the invitation. The default publisher uses [public discovery](host-setup.md#discovery-and-privacy). For a private network, start a manual publisher with the required network options instead.

Choose **Copy code** or press Enter to copy the full invitation. Choose **Show QR code** to display the same invitation for scanning. The countdown shows the time left. Use **Regenerate** to replace a code, including an expired one. The invitation can include current IP addresses to speed up the first connection. Kade omits these temporary addresses when it saves a host from an invitation. On the other desktop, choose **Add a machine** → **Invite code**. Anyone with the code can open shells on this account. Send it privately. It expires after five minutes and works once.

On the machine that issued the invitation, choose **Manage machines** → **Paired devices**. Compare the keys with `kade peer id` on each device. Select a device and confirm **Revoke access** to disconnect it and cancel outstanding automatic invitations. This does not remove SSH access. Anyone who controls the host account can run `kade peer invite`, `kade peer devices` and `kade peer revoke DEVICE_ID` in a shell.

After the first connection, choose **Manage machines** and type the host name or the first characters of its public ID. Select the result to open the host in the same window. Repeat the host flags on the command line to connect to several hosts at startup. Include `--local` to keep local terminals in the sidebar. Switching hosts keeps the other connections open. When you have more than one host open, choose **Disconnect host** to remove the selected host from this window. Its shells keep running.

Choose **Forget saved host** to remove an address. Check the action below the host name before you press **Enter**. **Forget on this device** removes the local address. **Forget on all devices** removes the shared address from the home list when it syncs. If two hosts have the same name, check the first eight characters of the public ID. The shell continues to run, and the host still has the device authorization. Revoke access on the publisher when you want to remove that authorization.

Each Iroh connection can have up to 32 active service streams. If Kade reports that the host has reached its stream limit, close a terminal view or a forward on that connection. Then try again. You can keep the device paired.

## Pair a device with owner approval

Start `kade host` on the host. In a second terminal on the host, run the publisher.

```sh
kade peer serve --pair-confirm
```

Send the private `kadepair2.` invitation to the device owner through a trusted channel. Keep the publisher terminal open. The invitation expires after five minutes and can pair one device.

On the client, save the invitation in a private file. Run this command as the same user who runs Kade desktop.

```sh
kade peer pair < invitation.txt > host-key.txt
```

The client displays an eight-digit code. The publisher displays a code and the public device ID for each pending request. Compare the codes on both devices. Enter one of these commands in the publisher terminal.

| Command | Result |
| --- | --- |
| `pending` | Show the code and device ID for each pending request. |
| `accept CODE` | Ask the matching device to confirm that it is still connected. Deny all other requests. |
| `reject CODE` | Deny this request. Keep the invitation open until it expires or you accept another request. |
| `cancel` | Close the invitation and deny all pending requests. Keep the publisher running. |

If the codes differ, reject the request. After you accept a code, the client must reply automatically within five seconds and before the invitation expires. You can still enter `cancel` during this wait. Closing standard input also cancels an open invitation. The publisher saves the device only after it receives the correct reply. If the client fails to reply, start a new invitation.

After the publisher displays `Paired`, the client writes the public key to `host-key.txt`. Use `kade-desktop --iroh-stdin < host-key.txt` or paste this key in **Add a machine** → **Invite code**. Remove the private invitation file.

Run `kade peer devices` on the host to list paired device IDs. Use `kade peer revoke DEVICE_ID` to disconnect a paired device. The shells continue to run. To restart the publisher with saved devices, use `kade peer serve --paired` with the same identity. Saved public keys continue to work.

The [automatic pairing flow](host-setup.md#connect-over-iroh) with `--pair-qr` grants access to the first device that presents the private invitation. It skips owner approval. You can also allow a device by public ID with `--allow DEVICE_ID`. To remove that grant, restart the publisher without that ID.

## Reopen machines

Start Kade without host flags to reopen the saved machines in each [workspace window](desktop.md#window-behavior). Kade records each list separately from pairing and sidebar order. **Disconnect host** removes a machine from the current window. You can still open it from **Manage machines**. Explicit host flags override the saved windows for that launch and leave the saved lists unchanged.

During an outage, Kade keeps the last known session headings and open tabs in the sidebar. The host connection retries after 1, 2, 4, 8, 16 and then 30 seconds. It continues at 30-second intervals while the machine is open. If the host denies access, Kade stops reconnecting. Use **Add a machine** to pair again.

## Share saved hosts

Pair each device with the Iroh host that will store the shared list. Select **Use current host as home** on each device. New connections stay on this device. To share a saved address, open the host and select **Save machine to home**. The home stores its display name and public key. Pair each device with the destination host to open its terminals.

Open **Manage machines** on desktop to refresh the list. Each client keeps a separate list and pending changes for each home. If the home goes offline or its network address changes, the client sends pending changes on the next successful refresh.

## Copy between machines

Copy text in a terminal on one host, switch to a terminal on another host and paste. Kade uses this computer's system clipboard. The home host only stores the shared list of machines.

## Publish workspaces for several Linux accounts

On NixOS, import Kade's account module and assign allowed device IDs to existing Linux accounts. Run `kade peer id` on each client to get its public ID.

```nix
{
  imports = [ inputs.kade.nixosModules.accounts ];
  services.kade.accounts = {
    alice.devices = [ "ALICE_DEVICE_ID" ];
    bob.devices = [ "BOB_DEVICE_ID" ];
  };
}
```

The `kade-accounts.target` starts one workspace and one publisher per account. Each runs as its account and has its own private state and authorization list. Get the public key from `journalctl -u kade-peer-alice.service`. Use that key on a device allowed for Alice. Each Linux account has its own key.

## Use one address for several accounts

Start each workspace and its publisher under its own account. Use a separate
unprivileged account with its own Kade identity for the directory. Give each
publisher a fixed UDP port if clients must reuse its address across restarts.
Use `kade peer serve --direct-only --port PORT --allow DEVICE_ID` to print an
explicit route for one publisher. Repeat `--allow` for other approved devices.

Create an operator-owned JSON file for the directory. Replace the example
addresses and device IDs with the publisher addresses and the output of
`kade peer id` on each client.

```json
{
  "accounts": [
    {"name": "alice", "address": "ALICE_KADE_ADDRESS", "devices": ["ALICE_DEVICE_ID"]},
    {"name": "bob", "address": "BOB_KADE_ADDRESS", "devices": ["BOB_DEVICE_ID"]}
  ]
}
```

Use a different publisher key for each account. Each address must have an
explicit route. Use up to 64 lowercase ASCII letters, digits, underscores,
or hyphens for each name. Start the name with a letter or underscore.

```sh
kade login-server --accounts /path/to/accounts.json --port 45450
```

Get the directory address from standard output. Give it to the approved
devices through a trusted channel. The directory uses direct Iroh routes.
Each device must be able to reach the directory and its selected publisher.

```sh
kade --server "account:alice@${DIRECTORY_ADDRESS}" list
KADE_SERVER="account:bob@${DIRECTORY_ADDRESS}" kade api catalog
```

The directory authenticates the device and returns one route if its policy
allows the device to use that account. The same device then opens a separate
encrypted connection to the publisher. The publisher applies its own grants.
Rex uses a root login proxy. The Kade directory runs under an unprivileged
account and only returns routes. Each Kade account starts its own workspace.

Replace the policy file atomically to apply changes to the next lookup. An
unreadable or invalid file denies all lookups. An empty device list denies
lookups for that account. To remove direct access, revoke the device on the
publisher as well. For a grant from `--allow`, restart the publisher without
that grant. Restarting the publisher leaves the account's workspace and shells
running. Removing only the directory grant leaves direct connections active.

On NixOS, set `services.kade.accounts.NAME.port` for each publisher. Use its
explicit address from the publisher journal in
`services.kade.accountDirectory.routes.NAME`. The module uses the account's
`devices` list for the directory grants. Set `services.kade.accountDirectory.port`
to give the directory a fixed UDP port. Read its address with
`journalctl -u kade-login-server.service`.

## Insert a file

Connect to an Iroh host and open a terminal. Select **Insert file** in the command palette and choose up to eight local files. You can also drag or paste files and folders into a terminal. For a group of files, a drop or a paste, check the host and file names. Press **Ctrl+Enter** to start the upload.

Choose **Insert folder** on a Unix desktop to copy a folder to an Iroh host. Check the destination and press **Ctrl+Enter**. Kade creates a new private destination for each copy. The [copy limits](#copy-limits) apply.

Folder uploads, downloads and drags between Unix hosts include hidden files and empty folders. Files in a folder keep their modification times and the owner's execute permission. Only the owner can read or write these copies. Individual file drops and clipboard images have no execute permission.

Kade copies symbolic links inside the folder as links. It skips sockets, FIFOs and devices. Kade copies a growing file up to its initial length. If a listed file becomes shorter, disappears or is replaced before Kade reads it, the copy fails. Select the folder itself. A link to the folder or a link that points outside it stops the copy. To copy external links, review their targets and use [the command line](#copy-files-between-machines) with `-r --allow-external-links`.

If the file is already on the host, choose **Insert host path**. Browse to a file or choose **Insert this folder**. Kade quotes the path for the shell. **Recent host paths** lists up to 20 paths for this host view. Use **Copy host directory path** to copy a folder name to your local clipboard.

The notice shows the current file, its position in the batch, and the percentage sent. Select **Cancel copy** or press **Esc** to stop the batch. Changing panes, tabs, hosts, or windows also cancels the upload. Kade cancels the upload if the target terminal exits or disconnects. If you cancel while Kade sends a file, the publisher discards the whole batch, including files sent earlier in that batch. Cancellation leaves your clipboard and terminal input unchanged.

After all files finish, Kade inserts the quoted host paths into the original terminal. If a dialog or the command palette has focus, Kade copies the quoted paths to your local clipboard. Close the dialog and paste the paths when you are ready.

**Insert file** accepts regular files. The [copy limits](#copy-limits) apply
to files. The publisher saves each file in a private directory beside the
workspace socket. The file remains available until the system cleans that
runtime directory. You can also upload from a shell and print the host path.

```sh
kade cp 'report draft.txt' : < host-key.txt
```

## Download a file

Select **Download file** in the command palette. Enter the absolute path on the host, then choose a new destination with the system picker. On Unix, you can enter a folder path. The [copy limits](#copy-limits) apply in both directions. Kade keeps existing files intact.

The progress notice shows the latest download. Select **Cancel download** or press **Esc** to stop it. Earlier downloads continue.

After you enter the path, choose [**Preview file**](file-preview.md) to read text, view an image, or move through a PDF one page at a time. To preview a file listed in the terminal, point at its name and press **Alt+Shift+Q** on Linux or **Cmd+Y** on macOS. Use **Save a copy** to keep a copy or **Open in system viewer** to open a temporary copy on your computer.

You can also choose a new destination from a local shell.

```sh
kade cp :/home/me/report.txt ./report.txt < host-key.txt
```
