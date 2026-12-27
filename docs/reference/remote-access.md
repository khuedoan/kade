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

## Copy files between machines

Use a saved machine name or a public key for `HOST`. Saved names are case-insensitive.
Give all sources on one machine. A leading `:` uses the remote host selected
by `--server`, `-S`, or `KADE_SERVER`. With the local workspace selected, Kade
reads a host key or private route from standard input instead. An explicit
`HOST:` takes precedence. You can mix a leading `:`, a saved name, and a
public key in one source list if they resolve to the same publisher. For a
copy between two remote hosts, name at least one.

Machine copies require compatible file services on each publisher. If the
copy reports a protocol mismatch, update Kade on the host named in the error.
Workspace commands such as `kade list` can still work with an older host.

Use `studio:project/file` or `studio:~/project/file` for a path relative to
the publisher's home directory. Use `studio:/srv/project/file` for an
absolute path. Kade rejects parent components and other users' home names.
The same write grants apply to both forms.

```sh
kade cp README.md LICENSE.md studio:
kade cp -rT studio:/home/me/project ./project
kade cp --progress studio:/home/me/report.txt laptop:
kade -S studio cp ':/home/me/output/*.txt' ./reports/
KADE_SERVER=studio kade cp report.txt :
```

Press **Ctrl+C** to cancel a copy. A canceled copy exits with status 130.
On Unix, a copy canceled by SIGTERM exits with status 143. If the host may
have published an upload, Kade reports that it cannot confirm the result.
A confirmed result keeps its usual exit status.

Use `HOST:` to upload each item into a private directory. The same device can
repeat the same command to reuse those paths. To update a changed file in
place, repeat the copy with `--replace`. For a recursive copy, use
`-r --refresh`. Keep the source paths and their order the same. Use a
different source path to save a separate private copy. For a named destination,
give its publisher a write grant. For a managed SSH publisher,
see [Allow named uploads on an SSH host](host-setup.md#allow-named-uploads-on-an-ssh-host).
Use an absolute directory path with no symbolic links. By default, the
publisher account must own the directory and have exclusive write access.
For example, an owned directory with mode `0755` can receive
a grant. On macOS, the directory can have an
access control list that only denies access, as in Downloads. Kade refuses
an extra access grant or a replacement that would remove a file’s access
control list. If a system path uses a symbolic link,
get the physical path with `pwd -P` inside the directory.

```sh
mkdir -m 700 "$HOME/incoming"
kade peer serve --paired --write-dir "$HOME/incoming"
```

Use the directory path to keep the source name. Specify a child path to set a
new name. Select the narrowest grant that lets you do the work.

- `--write-dir DIR` lets a device name a file in DIR. The device can also
  select a direct child directory to receive the file under its source name.
  On Unix, DIR can be a sticky temporary directory owned by the system or
  your account. You can only replace files that your account owns. This
  exception does not apply to tree grants.
- `--write-tree DIR` also lets a device select existing subdirectories
  at any depth below DIR. Kade checks ownership and access at each step.
- `--write-group-tree DIR` also permits group writes to owned directories and
  files if the publisher account belongs to their group.

Each authorized device can use the grants. If grants overlap, the most specific
one applies, even when that directory is unavailable. A failed check stops
uploads to that location only. Kade checks the directory again on each upload.
The grant applies to the configured path. If a build moves the output directory
to a backup and creates a new one at that path, the next upload uses the new
directory after the access checks pass. If the directory changes during an
upload, Kade stops publication to that location. Retry the copy after the build.

For the background publisher that `kade peer invite` or desktop SSH starts,
run these commands as the publisher account on the host. Use an existing
directory.

```sh
mkdir -m 700 "$HOME/incoming"
kade peer uploads allow dir "$HOME/incoming"
kade peer uploads list
```

The `dir` kind applies the rules for `--write-dir`. On Unix, use `tree` for
`--write-tree` or `group-tree` for `--write-group-tree`. By default, the
publisher discards the grant when it stops. To keep the grant when the
invitation publisher restarts, add `--remember` to the `allow` command.
You can use the same command to save an active grant of the same kind.

```sh
kade peer uploads allow dir "$HOME/incoming" --remember
kade peer uploads list --remembered
kade peer uploads withdraw "$HOME/incoming"
```

You can list saved grants and withdraw them while the publisher is stopped.
Withdraw a grant before you change its kind. After withdrawal, an enclosing
grant can still apply to the directory. If you remember a grant that
contains another grant, remember the inner grant first. The invitation
publisher checks access to each saved directory when it starts and on each
upload. A saved grant applies only to the invitation or desktop SSH publisher
for that device identity.

Withdrawal waits for publication already in progress. A waiting copy stops
if you withdraw its grant or add a more specific grant for its destination.
Start a new copy to use the new grant.

For `kade peer serve`, start the publisher again without a grant to withdraw it.

```sh
kade cp report.txt studio:/home/me/incoming/
kade cp draft.txt studio:/home/me/incoming/report-draft.txt
kade cp --replace report.txt studio:/home/me/incoming/report-draft.txt
kade cp --replace index.html main.css studio:incoming/
kade cp 'studio:/home/me/output/report[0-9]*.txt' ./reports/
```

Use an existing directory for multiple sources. Quote remote patterns so the
publisher selects the files. A pattern accepts `*`, `?`, and character
classes such as `[a-z]` or `[!0-9]` in each path component. Start a component
with a dot to match a hidden name. When a component contains brackets and no
`*` or `?`, Kade first looks for the exact name. The pattern
`'studio:[slug]/*.tsx'` selects matching files inside an existing `[slug]`
directory. Use `--wildcard` to expand brackets even when the exact name exists.
Use `--literal` to read the whole source path as text. Kade skips symbolic
links when it expands a pattern. Kade rejects a pattern with no matches.
The [copy limits](#copy-limits) also apply to downloads and copies between hosts.
Use `-r` for directories.

On Unix, an explicit source can be a symbolic link to a regular file or
directory. The copy uses the link's name and the target's contents. Use
`-r` for a directory target. By default, use a path without linked parents.

Use `--follow-parents` to resolve a linked parent in an explicit Unix source
or a local destination. The option also accepts a local link to a destination
directory. Kade writes inside that directory and keeps the link. With `-T`,
the destination itself must be an ordinary file or directory, or a new name.
In a remote pattern, Kade resolves the directory
before the first wildcard. It skips links in the results. This option cannot
change a publisher grant or replace a link at the final destination.

```sh
kade cp --follow-parents 'studio:current/reports/*.txt' ./latest/reports/
```

A recursive Unix copy keeps the exact target text of each symbolic link in
the tree. This includes dangling links and cycles. A target can contain up to
4,096 bytes, subject to the receiving filesystem's limit.

Review the targets before you use `--allow-external-links`. This option permits
absolute targets and relative targets that can leave the copied tree. A virtual
environment with an absolute Python link needs this option. If the source
contains an external link, Kade stops before it sends the tree and names the
link. The receiver also checks the links. A dangling link can need this option
if an existing destination entry can redirect it.

Kade skips FIFOs, sockets, and devices inside the tree. An explicit source of
one of these types causes an error.

When the destination is an existing directory, Kade keeps the source
name inside it. A trailing slash requires that directory to exist. For
an upload, select a directory within the publisher's grant. The same
access rules apply to each child directory.

Use `-T` (`--no-target-directory`) with one source to give the copy an
exact name. This lets you repeat the same command after it creates a
directory. Without `-T`, the second copy goes inside that directory.
Use an existing directory for a recursive wildcard.

When `kade cp` creates or replaces a file, it keeps the source modification
time to the precision of the destination filesystem. This applies to uploads,
downloads, and copies between hosts. On Unix filesystems that store permission bits, new files have mode `0600`, or
`0700` if the source has owner execute permission. By default, a replacement
also keeps the destination file's group and other read and execute permissions.

Use `--group-writable` for a local Unix download to an owned project that
permits writes by one of your groups. For example, the project can have
mode `0775` and its files can have mode `0664`. This option keeps group
write access on replaced files. Use `--write-group-tree` on the publisher
for the corresponding upload. Neither option allows writes to existing
files or directories that anyone can change. In a sticky temporary directory
owned by the system or your account, you can replace your own files.

Use `--preserve-mode` to copy all nine ordinary Unix permission bits on
regular files. With `-r`, the flag also keeps directory modes on downloads
and named uploads. New directories have mode `0700` by default. Directories
in `HOST:` uploads stay private. A replacement keeps the owner and group of
the destination file.
Both ends of the transfer must support directory mode preservation.

On Linux, FAT32, exFAT and SMB mounts can set the same permissions for all
files. On these mounts, readers of the destination folder can also see
unfinished copies. Kade accepts fixed permissions only when the account owns
the temporary entries, only that account can write to them and their access
is no wider than the parent folder allows. The mount can override
`--preserve-mode`.

For private files, use a private destination. On FAT32 and exFAT, the mount
options `dmask=0077,fmask=0177` restrict access to the owner. On SMB, check
the server's access rules as well as the mount permissions.

By default, Kade keeps readable, owned files with matching contents and adds
missing entries to directories. A retry keeps existing permissions and file
modification times. Copies that merge directories keep owned symbolic links
with identical target text. Different file contents or link targets cause an
error. Use `--replace` without `-r` to replace regular files. For multiple files, select an
existing destination directory. Use `-r --refresh` to update files when the
contents or copied attributes differ and to update changed symbolic links.
In a Unix download or named upload, refresh can also replace a regular file
with a symbolic link, or a symbolic link with a regular file, inside the tree.
Refresh keeps unrelated entries. Use
`--preserve-mode` with refresh to update the ordinary permission bits on
copied files and directories. On Unix, downloads and named uploads can
refresh existing files and directories if the receiver account owns them.
Group and other users must have no write permission. On macOS, these entries
must also have no extended access control list.
On Unix, a download or named upload can keep or replace an owned writable file
with multiple hard links. A replacement updates the copied name and keeps the
contents and permissions of the other names. Inside a copied tree, Kade keeps
matching read-only files with multiple hard links. A change to the contents or
type of such a file stops the copy. A directory conflict stops every copy.

```sh
kade cp -rT --refresh studio:/home/me/project ./project
kade cp -r --refresh ./project studio:/home/me/incoming/
kade cp -r --preserve-mode ./site studio:/home/me/incoming/
```

Kade receives and checks the entire batch before it publishes any destination.
A merge conflict or access error inside a tree identifies the relative entry
that failed.
A missing or unreadable source, a destination conflict found during these
checks, or cancellation before publication leaves the destination entries
as they were. Kade uses temporary storage beside the destination during these
checks. For a copy between hosts, each host must allow your device. Your device
streams the data between the hosts.

If an upload stops because the publisher crashes, the publisher checks for
unfinished uploads when it starts again. It removes temporary files only
when it can verify the publisher, the destination directory and the upload.
This check includes folders below a directory grant. If the volume is offline
or the directory has changed, the temporary files can remain. Kade leaves a
folder in place if it cannot verify the ownership marker. For a named upload,
Kade keeps the recovery record and tries again at the next start. The record
does not restore permission to upload.

Kade prints the paths to standard output after the batch succeeds. Progress
goes to standard error. Press **Ctrl+C** to cancel before publication.
The operating system renames entries one at a time. A crash, filesystem error,
or external change during publication can leave some entries in place.
Some filesystems cannot move an entry and check that its name is free in
one step. On Linux, Kade then uses a hard link for a new file when possible.
On NFS, Kade reserves an empty directory for a new folder. On Mac volumes
such as exFAT, Kade reserves a file name with a symbolic link to itself.
You cannot read a partial file through this link.
If the receiver stops between these steps, the link or an empty directory can
remain. A link at the file destination blocks a retry. Remove the link only
if you know that the interrupted copy created it. Then repeat the command.
When Kade detects a publication failure, it identifies the destination entry.
If the copy already published entries, Kade reports the count. Moving a whole
directory in one rename counts as one entry. When Kade must copy a directory
entry by entry, it counts each new file and directory.
If publication stops or the upload receipt is lost, repeat the command to
confirm matching entries and finish the remaining writes.

To read from a filesystem block, pass its ID with `--block`. Give one or more
regular files relative to the block root and a local destination. A block
supplies file contents only. A source with no host prefix uses the selected
workspace, which defaults to the local host. If a retry finds a file with
the same contents, it keeps the file. Use `--replace` without `-r` to replace regular files.

```sh
kade cp --block "$id" src/main.rs main.copy.rs
kade -S studio cp --block "$id" src/main.rs main.copy.rs
kade cp --block "$id" studio:src/main.rs ./checkout/
```

Use the device that opened the remote block. The publisher must still grant
access. The block keeps its original directory handle if the path moves.
Kade rejects absolute paths, parent components and links outside that directory.

### Copy limits

Before sending a folder, Kade lists its entries and measures each file.
It skips names added after this step. If a file grows, Kade reads up to
the initial length. This also applies to files you copy individually.
If a listed file disappears, is replaced before Kade opens it again, or
becomes too short, the copy fails. Retry to copy the new version.
Kade can still read changes made in place. Stop writes first if you need
all files to represent the same point in time.

A batch can have up to 2,048 sources and 16 GiB of transfer data. One file or folder can use the full budget.
Kade checks the total size before it stages files or sends their contents. The check counts the logical size of sparse files.
A folder archive includes file contents, headers, and padding. Update Kade on all devices if the copy service is unavailable.

If the destination reports free space, Kade checks that the download batch fits before it requests file data.
For uploads and transfers between hosts, the receiving host checks each item before it accepts that item's data.
Other writes can use the space after the check. The filesystem can allocate extra space for small files and directories.

The folders in a batch can have up to 131,072 entries and 32 MiB of entry paths in total. Each entry path can have up to 96 levels and 4,096 UTF-8 bytes. The host filesystem can have shorter path limits.

Kade extracts folder data into a temporary directory beside the destination.
It requests owner-only access. Linux mounts with fixed permissions can allow
other users to read this directory. Neither machine needs space for a
separate archive. The destination needs room for all entries until Kade
finishes checking the batch.

An inline preview can read up to 8 MiB. A clipboard image upload can send up to 64 MiB. You can drop up to eight paths into a desktop terminal at a time.

## Drag a file between terminals

Drag a file or folder from **Insert host path** onto a live terminal. You can
also drag the download icon from a file pane or a saved download notice. On the same host, Kade inserts the quoted path. For a
different remote host, check the source and destination and press **Ctrl+Enter**.
The copy passes through this computer. Neither host receives the other
host's credentials.

For a drop from a remote host onto a local terminal, Kade saves a private
temporary copy and inserts its quoted path. The copy stays available until
you quit Kade. Press **Esc** to stop a transfer.

## Forward a TCP port

Add `--forward PORT` to `kade peer serve` on the host. Repeat the option to allow more ports. Each port must belong to a TCP service on the host's loopback interface.

If the terminal shows a link such as `http://localhost:8080/app`, hold **Ctrl** and click it. On macOS you can also hold **Command**. For a local workspace, Kade opens the original URL. For an Iroh host, Kade forwards the host port and opens the same path through the desktop listener. Use an explicit non-default port.

To open a development server, focus its pane and choose **Open a service in the browser**. Select a port by process or port number. Kade opens an HTTP URL and uses an automatic forward for an Iroh host. The publisher must allow that port.

Windows connected to the same host in one desktop process share one listener per target. Closing one of these windows keeps the listener open. Stopping the forward in any window closes it for all windows on that host. Closing the last view of the host also closes its listeners.

Choose **Forward TCP port or socket** to see each local address, its destination, and the pane name at the time the forward started. Type a local address to find its listener. Choose **Show session forwards** to filter the list. **Remove abandoned forwards** removes stopped listeners and idle automatic forwards whose original pane has closed.

On Linux desktop, pass the saved host public key on standard input. Use the same Kade device identity that the publisher allows.

```sh
kade peer forward 8080 < host-key.txt
```

Use the printed loopback address to reach port 8080 on the host. To choose a fixed local port, add it after the host port. Press **Ctrl+C** to close the listener and its connections. In the Linux desktop app, open the command palette and select **Forward TCP port or socket**. Enter the port, then copy the local address.

## Forward to a Unix socket

On a Unix host, add `--forward-socket NAME=PATH` to `kade peer serve`. Use an absolute path to a Unix stream socket on the host. The name starts with a letter and contains up to 32 letters, digits, dashes, or underscores. The publisher allows only the socket names that you configure.

For example, start the publisher with `--forward-socket reports=/run/user/1000/reports.sock`. Enter `reports` in **Forward TCP port or socket** on Linux. The client gives you a local TCP address that reaches the named Unix socket over Iroh. To open the same forward from the Linux command line, run the following command.

```sh
kade peer forward reports < host-key.txt
```

On Linux, use `--listen-socket` to create a local Unix socket in place of the local TCP port. Supply a new path in an existing directory. Kade accepts local connections from the socket owner and removes its socket after **Ctrl+C** or `SIGTERM`.

```sh
kade peer forward reports --listen-socket "$XDG_RUNTIME_DIR/reports.sock" < host-key.txt
```

Each paired device with access to this publisher can use this socket name. Only publish services those devices can use. The name and listener use the same connection lifetime and stop controls as a TCP forward.

## Forward a local service to the host

Start the client service on local TCP port 3000. Enable the host port with `kade peer serve --reverse-port 8081`. On the device running the client service, run the following command on an authorized device.

```sh
kade peer reverse 8081 3000 < host-key.txt
```

On the host, connect to `127.0.0.1:8081` to reach the client at its loopback port 3000. The host accepts this forward only on the enabled port. One client can listen on that port at a time. **Ctrl+C**, `SIGTERM`, device revocation, or connection loss closes the listener. The host workspace and its shells continue to run.

## Run foreground forwards

Use `kade forward new` to run one or more forwards through the publisher
selected by the host key. A `-L LISTENER:DESTINATION` mapping listens on the
client and connects from the host. A `-R LISTENER:DESTINATION` mapping listens
on the host and connects from the client. Repeat either option for each mapping.

Give the publisher a grant for every host endpoint. For example, start it
with `--forward-endpoint 127.0.0.1:8080 --reverse-listen 127.0.0.1:0`.
Then run this command on the client.

```sh
kade forward new -L 0:127.0.0.1:8080 -R 0:localhost:3000 < host-key.txt
```

- A TCP listener accepts a port or a numeric IP address and port. A port by
  itself listens on IPv4 loopback. Use brackets around IPv6 addresses.
  `*:PORT` listens on all IPv4 interfaces. Use an explicit address whenever
  other machines need access to the listener.
- A TCP destination takes a host name or IP address and a nonzero port. The
  publisher resolves granted names at startup and uses those addresses until
  it exits. Use a numeric address to grant a specific IP address.
- Port zero lets the OS choose a free port. On the host, grant port zero on
  the exact listen address to enable this. The publisher can restore the
  assigned port for the same device when that device reconnects.
- Use an absolute Unix socket path in place of either TCP endpoint. Leave
  out colons and dot components in the path. The publisher grants each host
  socket path separately. It requires a private parent directory that the
  publisher owner controls. Local socket listeners also need a private parent
  directory. Create these directories before you start the forward.

To publish a Unix socket at `/run/user/1000/reports/api.sock`, pass
`--forward-endpoint /run/user/1000/reports/api.sock` to the publisher. Then
use `-L 0:/run/user/1000/reports/api.sock` on the client.

A socket listener uses owner-only permissions and needs a vacant path. The
publisher rejects links at a Unix destination. A destination service can
start after the forward. Each grant applies to the admitted devices of the
running publisher. Start the publisher with the grants you want each time.

Kade prints one `Local` or `Host` line per listener after all mappings open.
Press **Ctrl+C** to stop the command and close its listeners and connections.
If the publisher disconnects, Kade reconnects and uses the same listener
addresses. Open connections end when the link drops. A host listener can be
unavailable during the outage. For a direct-only address, restart the publisher
on the same UDP port so the client can find it again. Kade stops the command
if the publisher denies access, removes a grant, or cannot restore a listener
at its original address.

Use `kade forward list` to see the foreground forwards owned by your local
account. Each line shows the ID, direction, listener, destination, and host
key. Pass one or more full IDs to `kade forward close`. For example, use the
first field from the line for the listener you want to close.

```sh
kade forward list
kade forward close 1b15e8f9-74e5-42cf-ad7a-dec56cdefc27
```

Other forwards continue to run. The foreground command exits after its last
forward closes. You can close forwards while the publisher is unreachable.
Foreground forwards have the lifetime of their command. Workspace tunnel
blocks use the workspace block commands.

Forced termination can leave an unused Unix socket path. Check that the
socket belongs to the stopped forward before you remove the path.
