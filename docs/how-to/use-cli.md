# Choose a CLI target

Run these commands under the account that owns the workspace.
If you have no host yet, [start one](../reference/host-setup.md).

## Find the terminal

```sh
kade terminals
kade window list
kade block list
```

Use the first list for terminal names. The other lists show how terminals fit into the workspace.
For example, to read the visible screen of a terminal named `main`, run `kade capture --screen main`.
To interact with it, run `kade tty main`. Press **Ctrl+]** to detach.

## Create a session with two windows

```sh
kade session new Build --window '{"name":"Editor","argv":["vi"]}' --window '{"name":"Shell"}'
```

The host creates both windows in one revision. The second window is active. If either launch fails, the host stops the processes it started and leaves the workspace as it was. Omit the `--window` options to create an empty session. See the [initial window options](../reference/api.md#session-creation).

## Create a session with a split window

```sh
kade session new Build --window '{
  "name": "Editor and shell",
  "layout": {"split": {
    "axis": "x", "ratio": 0.6,
    "first": {"pane": {"argv": ["vi", "Makefile"]}},
    "second": {"pane": {}}
  }}
}'
```

The editor opens on the left and a shell opens on the right. To divide a pane again, give that child a `split` with its own two children. Repeat `--window` to start other windows in the same session.

## Add a split window to an existing session

```sh
kade window new --session Build --name Tools --layout '{
  "split": {
    "axis": "x", "ratio": 0.6,
    "first": {"pane": {"argv": ["vi", "Makefile"]}},
    "second": {"split": {
      "axis": "y", "ratio": 0.5,
      "first": {"pane": {"options": {"label": "Build"}}},
      "second": {"pane": {"options": {"label": "Logs"}}}
    }}
  }
}'
```

This opens the editor on the left and two shells on the right. All three panes appear together. Use `--no-session` to open the window outside named sessions.

## Add a layout beside a pane

Run this command from the pane to split. The two shells take the bottom 40 percent of the space.

```sh
kade window split down --percent 40 --layout '{
  "split": {
    "axis": "x", "ratio": 0.5,
    "first": {"pane": {"options": {"label": "Build"}}},
    "second": {"pane": {"options": {"label": "Logs"}}}
  }
}'
```

Use `--block BLOCK` to select a pane from another terminal. Add `--group-with BLOCK` to split beside the smallest group that contains both panes.

## Choose a host

By default the CLI uses the local [workspace socket](../reference/configuration.md#file-locations).
If you started another local host with `KADE_SOCKET`, use the same value for the CLI.
For a remote workspace, first [authorize this device](../reference/device-access.md).
Save the public key or Kade address from the publisher. Use the saved label in
workspace commands.

```sh
kade hosts add build "$HOST_ADDRESS"
kade hosts check build
kade -S build session list
kade -S build tty main
```

Set `KADE_SERVER=build` to select the host for each workspace command in your
shell. Use `kade -S local terminals` to list local terminals in that shell.

## Choose an output format

Use `kade api catalog` for a JSON snapshot. Use `kade api watch` for one JSON snapshot per line.
To run a job and capture its result, use [a shell script](shell-script.md).
For an interactive shell, see [completions and the command list](../reference/cli.md).

Use `kade --help` for the command groups and `kade run --help` for the options of one command.
Put `--` before a program and its arguments, as in `kade run --wait -- git status --short`.

## Correct a target selector

If a session, window, pane, or block selector has no match, Kade reports the
selector on standard error and returns status 3. An ambiguous selector also
returns status 3. Use `kade session list`, `kade window list`, or `kade block list`
on the same host to find a full ID.

In a script, `kade wait` returns 124 on timeout. A child status passes through
unchanged, including status 3. Check the diagnostic on standard error to
identify a target error.
