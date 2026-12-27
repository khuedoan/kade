# Automate with the CLI

See [Control a running desktop](desktop-control.md) to run desktop commands and open files or links from a hosted shell.

Run `kade --help` to list the commands. Add `--help` to a command to see its options.
Generate a completion script with `kade completions SHELL`. The Nix packages install
Bash, Fish and Zsh completions in the shell directories. To load the PowerShell
script in a Nix profile, dot-source `$HOME/.nix-profile/share/powershell/Completions/kade.ps1`.

## Select a workspace host

Use `--server SERVER` or `-S SERVER` to select a host for workspace commands.
The option takes precedence over `KADE_SERVER`. Use `--server local` to select
the default local socket when `KADE_SERVER` is set. The default socket still
uses `KADE_SOCKET` when set.

`SERVER` accepts a saved label, a public key, or a Kade address from the publisher.
Labels ignore letter case. A saved key uses its saved route. A key with no saved
route uses public discovery. The remote host must grant access to this device.
Use `unix:///absolute/path` to connect to a specific workspace socket.

Use `account:NAME@DIRECTORY_ADDRESS` to select an account through a
[Kade account directory](remote-access.md#use-one-address-for-several-accounts).
The directory and the selected publisher must both authorize this device.

The selected host resolves resource names and runs the requests. With a remote
host or a specific socket, the CLI uses no block or session from the invoking
shell. Specify an absolute path on that host for `--cwd`. If you omit `--cwd`,
the host chooses the working directory. Lua files, standard input, and named actions
from `config.lua` are read on the CLI machine.

For [file copies](remote-access.md#copy-files-between-machines), use a leading
colon to select the remote host. For example, `kade -S studio cp report.txt :`
uploads a file to `studio`. An explicit `HOST:` takes precedence.
`kade cp --block` uses the selected workspace for a source with no host prefix.

`kade host`, `kade server`, and `kade config reload` require the local workspace.
Peer commands take their own host arguments. Commands that read local settings,
such as `kade config check`, and commands that manage saved hosts ignore `KADE_SERVER`.

## Manage saved hosts

| Command | Result |
| --- | --- |
| `kade hosts [list] [--json]` | Lists the label, public key, and directory of each saved host. |
| `kade hosts add LABEL ENDPOINT [--local]` | Saves a public key or Kade address under a label. Use `--local` to save on this device. |
| `kade hosts edit HOST [--label LABEL] [--endpoint ENDPOINT]` | Changes the label or route in its original directory. The new route must use the same public key. |
| `kade hosts remove HOST` | Removes the saved entry from its original directory. |
| `kade hosts check [HOST...] [--json]` | Reports whether each selected host answers workspace requests. If you omit the host, it checks all saved hosts. |

For `HOST`, use a saved label or public key. If more than one record in the
same directory has a label, use a public key. A local record takes precedence
when both directories have the same label.

When you select a home host in Kade, new entries go to the shared directory
by default. While the home host is unavailable, the CLI lists cached entries
and keeps edits on this device. The next successful refresh sends the edits
to the home host. Run `kade hosts list` to refresh labels for workspace commands.
Without a home host, the CLI stores new entries on this device.

## Run workspace commands

| Command | Result |
| --- | --- |
| `kade server device-policy [--json]` | Reports the [administrator restrictions](device-policy.md) on this computer. No server is required. |
| `kade whoami [--json]` | Shows the host, protocol, session, window, block and process IDs. |
| `kade events [-s SESSION \| --all] [--json] [--timeout DURATION]` | Streams events from the selected host. |
| `kade list [--json\|--table]` | Lists named sessions on the selected host. `kade ls` and `kade session list` give the same list. |
| `kade session inspect [SESSION] [--json]` | Shows a session with its active window and all its windows and blocks. |
| `kade window inspect [WINDOW] [--session SESSION] [--json]` | Shows the selected window, its layout, focus and zoom. |
| `kade tty [BLOCK]` | Attaches the current terminal to a block. The default block is `main`. Press **Ctrl+]** to detach and leave the shell running. |
| `kade terminals` | Lists terminal names, process IDs and viewer counts, including terminals held for Undo. |
| `kade run -- COMMAND [ARG...]` | Starts a terminal job and prints its terminal handle. |
| `kade run --wait -- COMMAND [ARG...]` | Starts a job and returns its exit status when it ends. |
| `kade wait [--timeout DURATION] [--] BLOCK` | Waits for a block's process and returns its exit status. |
| `kade wait --window ID [--timeout DURATION]` | Waits until the window closes, including when its last block exits or moves out of the window. |
| `kade wait --session SESSION [--timeout DURATION]` | Waits until the host closes or deletes the session. Use a name or an ID. |
| `kade capture [--screen] [--to-cursor] [--format text\|vt\|html] [--] NAME` | Prints the terminal history. Use `--screen` for the current screen. |
| `kade send --submit NAME [TEXT]` | Writes the text and carriage return in one input. If you pipe the text, Kade removes one final line break before submitting it. |
| `kade undo` | Restores the last eligible close by this caller on this host. Prints the committed version and restored windows. Local commands share a history. Each paired device has its own history. |
| `kade block types` | Lists installed block types, methods and streams. |
| `kade block inspect BLOCK` | Shows the block ID, type, session, name, label, process and placement when available. |
| `kade block list [--session SESSION] [--json\|--table]` | Lists each live block, its type, owner and placement. Detached blocks have no location. |
| `kade block new [SESSION]` | Starts a shell outside the window layout. The result contains `name` and `process`. Use `process.block` for block commands. |
| `kade focus STEP [-s SESSION \| --ungrouped] [--wrap]` | [Moves focus](#move-focus) to a visible pane or another window. Prints the catalog version. |
| `kade block focus BLOCK [WINDOW] [--zoom]` | Selects a visible block and its window. Use `--zoom` to show only this block. Omit it to clear zoom. |
| `kade block detach BLOCK WINDOW` | Removes the terminal from the window and keeps it running in its session. An empty window closes. |
| `kade block place BLOCK WINDOW DIRECTION [--anchor BLOCK] [--group-with BLOCK] [--percent N] [--request-id ID]` | Adds a detached block to a window in the same session. |
| `kade block move BLOCK FROM TO DIRECTION [--keep-focus] [--anchor BLOCK] [--group-with BLOCK] [--percent N] [--request-id ID]` | Moves a running block within one window or between windows in the same session. |
| `kade block swap FIRST SECOND` | Exchanges the positions of two placed blocks in the same session. Use block IDs or names. |
| `kade session new [NAME] [--id ID] [--window JSON]...` | Creates a session and starts all terminals in its [initial windows](api.md#session-creation) in one revision. Each window can contain one terminal or a split layout. Omit `--window` for an empty session. Prints one JSON receipt with `id`, `name`, `version`, and `initial_windows`. Reuse `--id` and all create arguments for an exact retry. |
| `kade block close BLOCK...` | Closes panes from one tab as a group with Undo. A single detached block or service stops immediately without Undo. |
| `kade session close SESSION` | Hides a session and keeps its shells running for one minute by default. Use a name or an ID. |
| `kade session undo SESSION` | Restores a session held in your command line Undo history. Prints the committed version and the restored windows. |
| `kade session rename --current NAME` | Renames the named session that contains the current block. |
| `kade window list [--session SESSION] [--json\|--table]` | Lists windows, their positions, block counts and active state. JSON records also contain the layout. |
| `kade api watch` | Prints a complete workspace snapshot on each change, including sessions, windows and unplaced terminals. |
| `kade window focus ID` | Selects a window in its session and keeps its focused block and zoom. |
| `kade window new [--session SESSION\|--no-session] [--cwd DIR] [-- COMMAND ARG...]` | Opens a window and prints its record. The window inherits the current session unless you specify a different session or use `--no-session`. |
| `kade window new [--session SESSION\|--no-session] --layout JSON [--name NAME] [--id ID] [--request-id ID]` | Starts a complete [split layout](api.md#window-build) in one revision and prints the build receipt. Put each terminal's command and options in the layout. To retry after a lost reply, reuse `--request-id` and the same scope and layout arguments. |
| `kade window split [ID ANCHOR] [DIRECTION] [OPTIONS] [-- COMMAND ARG...]` | Splits the anchor block and prints the updated window record. |
| `kade window split [ID ANCHOR] [DIRECTION] --layout JSON [--group-with BLOCK] [--percent N] [--request-id ID]` | Starts the panes beside the anchor in one revision and prints a [window build receipt](api.md#window-build). |
| `kade window rename ID NAME` | Sets the window name on all connected clients. Pass `""` to restore the automatic title. |
| `kade window move ID... [--before WINDOW]` | Moves the windows before a window in one of the selected sessions or to the end. The windows keep their session and their relative order in the host catalog. |
| `kade window session SESSION ID...` | Moves the windows to a session by name or ID. Use `--none` in place of `SESSION` to remove the session assignment. |
| `kade window close ID...` | Closes the selected windows together, including panes added after selection. Undo keeps their shells alive for one minute by default. |
| `kade window undo ID` | Restores the retained window close that contains this window. Prints the committed version and a one-element array for the specified window. |
| `kade send NAME [TEXT]` | Sends literal input to the block. Kade reads standard input when you omit the text. Include a carriage return to submit a command. |
| `kade send-key NAME KEY [--action ACTION]` | Sends a key in the current terminal mode. The default action is `press`. Use `repeat` for a held key and `release` when you release it. |
| `kade actions` | Lists [built-in actions](actions.md), their arguments and the commands a trusted host can request. |
| `kade config check [FILE] [--json]` | Checks the local Lua file and its shortcuts. Reports [host settings](configuration.md#check-the-configuration) without a running host. |
| `kade config reload [--json]` | Asks the running local host to [reload its own settings](configuration.md#reload-host-settings). Reports the configuration generation. |
| `kade keymap [FILE]` | Prints effective key bindings, unassigned keys and shortcut modes. The default file is `config.lua`. |
| `kade client do ACTION [ARG ...] [--client CLIENT]` | Sends a [desktop action](desktop-control.md) to the selected client. For example, `kade client do pane.split right` splits the focused pane. |
| `kade action NAME [--block BLOCK] [--client CLIENT] [KEY=VALUE ...]` | Runs a named action from the local `config.lua` file. |
| `kade block control BLOCK status` | Prints the controller and the queue of waiting attachments as one JSON record. |
| `kade block control BLOCK watch` | Prints the current status and streams changes as JSON lines. |
| `kade block control BLOCK request` | Joins the control queue and streams the state of this attachment as JSON strings. |
| `kade block control BLOCK take` | Takes control and streams the state of this attachment as JSON strings. |

The session, window, and block list commands print a table when standard output
is a terminal. The block table shows ID suffixes. The tables can shorten cells
to fit the terminal width. An empty table contains only the headings.
When you pipe or redirect the output, the default is one JSON record per line.
An empty list gives no output in this format.
Use `--json` for a single JSON array, including `[]` for an empty list. Use
`--table` to select the table when you redirect the output. When Kade cannot
read the terminal width, it uses 80 columns.

Use `--screen`, `--format vt`, and `--format html` while the job runs. After exit, use `kade capture NAME` for plain text. The host keeps captured text and the exit status of up to 32 completed jobs until restart. For a job with a large history, the host keeps the final screen. Set `KADE_SOCKET` to select a different local host socket. To automate the workspace directly, see the [workspace socket API](api.md).

Use `kade send-key main space` to press Space. Use `ctrl+space` to hold Ctrl while you press Space. For shifted symbols, `send-key` uses US key positions. For example, `shift+1` sends `!` in normal text mode. To send literal text, use `kade send main 'Hello!'`. The desktop uses the active keyboard layout.

Keep standard input open while `block control` holds or waits for control. Send `request`, `take`, or `release` on its own line to control the same attachment. The command prints `"watching"`, `"waiting"`, or `"controlling"` when its state changes. Closing standard input releases the claim and exits.

## Use a block without a window

A terminal can run without a window. A service belongs to a session or runs ungrouped. Use `kade block types` to see the operations that each type supports.

| Command | Result |
| --- | --- |
| `kade block new [SESSION] --kind filesystem --root DIR` | Opens a filesystem rooted at an absolute host directory. |
| `kade block new [SESSION] --kind dial-tunnel --port PORT` | Defines a connection to one loopback port on the host. |
| `kade block new [SESSION] --kind listen-tunnel [--port PORT]` | Starts a loopback listener and returns its port. A local listener can use a free port. A remote listener requires a specific port with a reverse forwarding grant. |
| `kade block new [SESSION] --kind NAME` | Starts a block for a [host-installed provider](api.md#executable-providers). |
| `kade block call BLOCK external METHOD [--args JSON]` | Calls an installed method with its declared argument fields. The default object is `{}`. |
| `kade block assign BLOCK [SESSION]` | Moves a service to the selected session. Omit the session to ungroup it. |
| `kade block call BLOCK metadata` | Returns a terminal's title, display directory and exit code. |
| `kade block call BLOCK stat [PATH]` | Returns details for a path under the filesystem root. |
| `kade block call BLOCK list [PATH]` | Lists the names in a directory. Omitting the path selects the root. |
| `kade block call BLOCK endpoint` | Shows the fixed loopback endpoint of a tunnel. |
| `kade block stream BLOCK screen` | Prints the visible terminal screen. |
| `kade block stream BLOCK read PATH` | Writes the contents of a regular file to standard output. |
| `kade block stream BLOCK connect` | Connects to a dial tunnel and relays bytes through standard input and output. |
| `kade block stream BLOCK accept` | Waits for one incoming connection on a listen tunnel and relays it. |

For example, run this in a checkout with a `Cargo.toml` file and `jq`. Paths are relative to the filesystem root. The host rejects symbolic links and paths that leave the root.

```sh
files=$(kade block new --kind filesystem --root "$PWD" | jq -er '.block')
kade block call "$files" list
kade block stream "$files" read Cargo.toml
kade block close "$files"
```

## Install the terminal description

On macOS and Linux, a shell starts with `TERM=xterm-256color` until you install the Kade capabilities. Install ncurses and OpenSSH, then run these commands for your own account.

```sh
kade terminfo status
kade terminfo setup --dry-run
kade terminfo setup
```

Setup compiles `xterm-kade` with `tic` under `~/.terminfo`. It uses the terminal engine’s pinned capabilities and adds `Pst` for OSC 7501 program status reports. The host answers terminal name queries with the `TERM` value it passed to the process. It creates `ssh_config` in the Kade configuration directory and puts its `Include` line first in `~/.ssh/config`. The rule sends `xterm-256color` to SSH destinations until you install the Kade entry there. It applies only when the local terminal uses `xterm-kade`. New shells pick up the change. Use `kade terminfo setup --entry-only` to install the entry alone. Set `KADE_TERM` in the server environment to select an explicit terminal type.

```sh
kade terminfo host install user@build
kade terminfo host list
kade terminfo host forget build
```

The remote account needs `tic`. A successful installation adds the supplied SSH alias to the local rule. The alias applies to all logins that use it. Forgetting an alias leaves the remote entry in place. `kade terminfo remove` removes the rule and its Include line. It keeps the compiled entry for existing shells. Setup and removal preserve unrelated SSH settings and stop at symbolic links or conflicting files.

Use `--json` for machine-readable results. `kade terminfo show` prints the source for `tic`.

## Select a resource

Use a full ID, a unique hexadecimal ID suffix or a label. Labels ignore letter case. An exact terminal handle such as `main` takes priority over a label. A full ID always refers to that identity. If a label or suffix is ambiguous, use one of the IDs in the error. Window positions start at 1 in the listed order. With `--session`, the position is relative to that session.

Inside a shell, `KADE_BLOCK` is the stable block ID and `KADE_TERMINAL` is the terminal handle. `kade whoami --json` reports the current placement. A detached block has no window. A command outside a hosted terminal has no block, window or session. If a saved block ID is stale, commands that depend on it fail.

When you omit a selector, `session inspect` uses the invoking session and `window inspect` uses the containing window. Outside Kade, specify the session or window if more than one is available. To restore a closed window, use its full ID with `window undo`. If a restore reply is lost, Kade retries the selected close. Each new invocation of `kade undo` selects the most recent close still held for that caller.

## Move focus

Use `-s SESSION` or `--session SESSION` to select a named session. Use `--ungrouped` to select windows outside named sessions.

When you omit both options, Kade uses the scope of the current block. If there is no current block, Kade uses the only scope on the host. Each named session counts as one scope. Ungrouped windows count together as one scope. If more than one scope exists, specify one.

| Step | Result |
| --- | --- |
| `next`, `prev` | Select the next or previous visible pane in layout order. |
| `left`, `right`, `up`, `down` | Select a neighboring pane by position in the active window. |
| `next-window`, `prev-window` | Select the next or previous tab in the scope. Each tab keeps its focused pane and zoom. |

Moving to another pane clears zoom. At an edge, the command succeeds without a change.
Use `--wrap` to continue from the opposite edge. A scope with no windows returns an error.

```sh
kade focus left -s Work
kade focus next --wrap -s Work
kade focus prev-window --ungrouped
kade window inspect -s Work --json
```

To select a specific name or ID, use `kade block focus BLOCK` or `kade window focus WINDOW`.
These commands also accept labels such as `next` and `prev`.

## Wait for a block, window, or session

Use `kade window list` to find the window ID. The wait ends when the window leaves this list.

Sessions and windows can share a label. Use `kade session list` to find a session ID when more than one name matches. Session names cannot consist of exactly 32 hexadecimal digits. Kade reserves these strings for IDs so a command for a deleted session cannot select another session by name.

The host resolves a session name once. If a client renames the session, the wait follows the same ID. A session can stay open with no windows. Closing a window or session ends the wait immediately, even if another client then uses Undo.

By default, the command waits until the target ends or the host disconnects. For a time limit, give a whole number of seconds or add `ms`, `s`, `m`, or `h`. The timer starts on the host. Use zero to check the current state. A timeout leaves the process, window, and session open.

```sh
kade wait --window "$window_id" --timeout 30s
kade wait --session Build --timeout 5m
kade wait "$block_id" --timeout 250ms
```

A closed window or session returns status 0. A timeout prints `Wait timed out` and returns status 124. An unknown or already closed window or session is an error. Waiting for a block returns the child process status, including when you used `--keep-open`. A child can also return status 124.

Both `wait` and `run --wait` return the exit code of the original child. If the child was the last process to close the terminal, you can capture its final output immediately. If a background process still has the terminal open, Kade reports the exit code while output can still arrive. In this case, Lua can receive terminal events after `child_exit`.

If a foreground command exits with an error in less than 250 ms, Kade keeps the block visible. Press **Enter** to close it. The prompt does not change the exit code or the captured job output. Detached jobs do not wait for dismissal.

If a block name starts with a dash, put `--` before the name. For example, use `kade wait --timeout 1s -- --window` or `kade capture -- --help`.

## Capture up to the cursor

Use `kade capture "$block_id" --to-cursor` to read the text before the cursor in a live block. The capture excludes the cell under the cursor and the rest of the screen. When the last column is full and the next character will wrap, the capture includes that last character.

Add `--screen` to leave out scrollback. Select `--format vt` or `--format html` to keep formatting in the selected range. Use `kade wait --help` and `kade capture --help` for the complete command syntax.
