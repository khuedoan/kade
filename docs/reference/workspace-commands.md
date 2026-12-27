# Automate a workspace

Run these commands with a local `kade host` process. Set `KADE_SOCKET` to select its Unix socket if it uses a custom path. Use `kade window list` to get window IDs and block IDs. Use `kade --help` for the full command list.

| Command | Result |
| --- | --- |
| `kade window move ID [--before WINDOW]` | Moves the window before the specified window ID. Omit `--before` to move the window to the end. |
| `kade block move BLOCK FROM TO left\|right\|up\|down [--anchor BLOCK] [--percent N]` | Moves a live block beside the anchor in the same window or another window in the session. The command prints the destination window, the terminal binding and the catalog version. The host closes an empty source window. |
| `kade block swap FIRST SECOND` | Exchanges two block positions in one window or across two windows in the same session. The shells and split sizes stay the same. |
| `kade window resize ID BLOCK AMOUNT` | Changes the block's share of its nearest split by a signed number of percentage points. Use a whole number from -128 to 127. |
| `kade window resize-divider ID FIRST SECOND PERCENT` | Sets the first side of the split that separates the two blocks. Give the block IDs in layout order and a whole percentage from 1 to 99. |
| `kade window balance ID` | Gives adjacent columns equal widths and stacked rows equal heights. |
| `kade activity watch` | Prints one JSON array per line. The first line contains the current Activity reports. Each subsequent line replaces the previous array. An empty array means there are no reports. |

Explicit split sizes range from 1 through 99 percent. Use `kade window list` to read the updated layout after a command.

## Move a block and set its size

Use `--anchor` or `--after` to select one destination block. If you omit the anchor, Kade selects the first other block in the destination window's `layout.blocks` list. Use `--percent` or `--ratio` to give the moved block a whole percentage from 1 to 99. If you omit the percentage, the host uses its split policy.

This example uses `jq` to read IDs. One command moves a running shell below the anchor and gives it 40 percent of the height. The first window closes.

```sh
source_window=$(kade window new)
destination_window=$(kade window new)
from=$(printf '%s\n' "$source_window" | jq -er '.id')
to=$(printf '%s\n' "$destination_window" | jq -er '.id')
pane=$(printf '%s\n' "$source_window" | jq -er '.layout.blocks[0]')
anchor=$(printf '%s\n' "$destination_window" | jq -er '.layout.blocks[0]')
kade block move "$pane" "$from" "$to" down --anchor "$anchor" --percent 40
```

Use the same window ID twice to move the shell within its window. This command gives the shell the left 30 percent of the split.

```sh
kade block move "$pane" "$to" "$to" left --anchor "$anchor" --percent 30
```

The shell keeps its process and block IDs. If the block had focus in its source window, the destination window becomes active and the block keeps focus.

## Watch for blocked programs

The Activity stream includes the highest-priority report for each live block that reports status. Use `jq --unbuffered` to print each matching record as it arrives.

```sh
kade activity watch | jq --unbuffered -c '.[] | select(.activity == "blocked")'
```

Press Ctrl+C to stop the watch. See [program status integration](program-integration.md) for how programs report status.
