# Customize Kade with Lua

Put your preferences, shortcuts, [panels](#build-a-panel), and custom actions in a Lua file named `config.lua`.

On Linux and macOS, save the file at `~/.config/kade/config.lua`. If you set `XDG_CONFIG_HOME` to an absolute path, Kade reads `$XDG_CONFIG_HOME/kade/config.lua` instead. Use UTF-8 and keep the file at or below 128 KiB.

## Desktop settings

Choose **Settings** in the command palette. Use **Search settings** to find a theme,
terminal color, font control, or shortcut. The terminal preview shows the draft
palette and font. Select **Save** to apply the changes to all Kade windows on this
computer.

Kade saves these overrides in `desktop-settings.json` in the configuration
directory. An override applies over the corresponding Lua setting. **Reset**
restores the Lua value, or the Kade default when the Lua file has no value.
**Discard draft** returns to the current files. **Reload saved** reads the files again.

### Import a terminal theme

1. In **Settings**, select **Appearance**.
2. Under **Edit palette**, select **Light** or **Dark**.
3. Select **Import theme…** and choose a Ghostty theme or an iTerm2 `.itermcolors` file.
4. Check the terminal preview. Select **Save** to apply and store the theme, or **Cancel** to return to your draft.

Kade uses the file name as the theme name. To reuse a theme, select a palette, select the theme
under **Terminal themes**, and select **Save**. You can reuse a saved theme after you remove the
source file. If a different theme already uses that name, rename the source file and import it again.

Ghostty themes accept six-digit RGB values and palette indices from 0 to 255. Kade accepts XML
and binary iTerm2 presets, including Display P3 colors converted to sRGB. For an iTerm2 preset
with two variants, Kade imports the matching variant and adds **Light** or **Dark** to its name.
Files must be 128 KiB or less. The import updates the terminal colors present in the file.

### Record shortcuts

The shortcut recorder accepts one chord per built-in action. A recording replaces
that action's global bindings. **Key name** follows the layout and is the default.
**Position** saves a [physical key code](terminal-input.md#bind-logical-and-physical-keys).
If a key has no known position, the recorder asks you to select another key or use **Key name**.

Use Ctrl, Alt, or the platform modifier, or use a function key. The recorder
reserves platform shortcuts such as Cmd+Q on macOS. Use `config.lua` for
multi-key sequences, modes, custom actions, and host settings.

Select **Open config.lua** to open the Lua file in your system editor. If the
file does not exist, Kade opens its directory.

## File locations

| Contents | Default on Linux and macOS | Override |
| --- | --- | --- |
| Configuration and restart rules | `~/.config/kade/` | `XDG_CONFIG_HOME` |
| Saved hosts and new device identities | `~/.local/share/kade/` | `XDG_DATA_HOME` |
| Desktop layouts and host recovery | `~/.local/state/kade/` | `XDG_STATE_HOME` |
| Workspace socket | `$XDG_RUNTIME_DIR/kade/tty.sock` | `KADE_SOCKET` for the host and CLI |

To run a separate host, set `KADE_SOCKET` to an absolute socket path in a private directory before you run `kade host`. Use the same value for the CLI. To connect the desktop, name the socket `tty.sock` and pass its directory to `kade-desktop --host-dir`.

Kade ignores empty and relative XDG paths. On Linux, the workspace host needs a runtime directory. On macOS, if `XDG_RUNTIME_DIR` is unset, the host uses `$XDG_STATE_HOME/kade/run/tty.sock` or `~/.local/state/kade/run/tty.sock`.

## Lua environment

Kade reads Lua 5.4 source. Each configuration has its own Lua state with an 8 MiB memory limit. File evaluation and each action or panel callback have separate budgets of 1,000,000 Lua instructions. A callback can keep values between calls until the next reload.

Use the following functions in `config.lua`.

| Library | Functions |
| --- | --- |
| Base | `assert`, `error`, `ipairs`, `next`, `pairs`, `select`, `tonumber`, `tostring`, `type` |
| `math`, `utf8` | All functions |
| `string` | `byte`, `char`, `format`, `len`, `lower`, `reverse`, `sub`, `upper` |
| `table` | `concat`, `insert`, `pack`, `remove`, `sort`, `unpack` |

The configuration cannot read files, start processes directly, load more code, or call the workspace API. Actions can send terminal input or run a Kade command. Only install actions you trust. Use [`kade lua`](host-lua.md) for scripts that need the workspace API.

## Reload settings

The desktop watches the local configuration directory and the target of a `config.lua` symbolic link. When you save or replace a configuration file, the changes apply to all host views on this desktop. If you delete a file, Kade uses the remaining settings and the defaults. To read the file again, select **Reload configuration** in the command palette.

The desktop validates the files and the shortcuts before it applies a change. If an edit fails, the desktop shows an error and keeps the last valid settings. It pauses client control until the file is valid again. A successful reload resets active shortcut modes and incomplete key sequences.

The desktop uses the configured font size when it opens a window. Zoom changes apply to the open window.

```lua
local size = 16

return {
    terminal = {
        font_size = size,
        font_family = "Fira Mono",
        padding_x = 10,
        padding_y = 6,
    },
    workspace = {
        compact = true,
        sidebar_width = 200,
        dim_unfocused = true,
        inactive_content_opacity = 0.8,
        inactive_background_opacity = 0.5,
        pane_headers = false,
    },
    shortcuts = {
        bindings = {
            ["ctrl+b > t"] = "window.new",
            ["ctrl+b > n"] = "session.next",
            ["ctrl+b > p"] = "session.previous",
            ["alt+f"] = false,
            ["alt+r"] = "mode.enter resize",
            ["alt+d"] = "Show working directory",
        },
        modes = {
            resize = {
                bindings = {
                    left = "pane.resize shrink",
                    right = "pane.resize grow",
                    enter = "mode.exit",
                },
            },
        },
    },
    actions = {
        ["Show working directory"] = function(context)
            if context.pane then
                return { send = "pwd\r" }
            end
        end,
    },
}
```

## Reload host settings

Each host reads its own `config.lua` at startup. To apply changes without a restart,
save the file and run these commands on the host machine.

```sh
kade config check
kade config reload
```

The check reads the file in the CLI account's configuration directory. The reload
uses the host process's configuration directory. These can differ if the host
uses another `XDG_CONFIG_HOME`. The reload takes no file argument. It uses the
same private local channel as `kade server stop`. If `KADE_SERVER` selects a remote
host, use `kade --server local config reload` to select the local host.

The host applies the [limits](session-restore.md#set-host-limits), default directory,
and startup command to new work. Split balancing applies to future splits and pane
moves. The Undo period applies to future closes. Existing shells, layouts, and Undo
deadlines stay intact. The [scrollback setting](session-restore.md#keep-terminal-text-after-a-clean-shutdown)
controls the next clean shutdown. A reload does not change desktop preferences,
device access, or program restart rules.

On Unix, after a successful reload, the host reads the login PATH again the
next time a direct program launch needs it.

If the file is absent, the host uses the defaults. If the host cannot read or
validate the file, it keeps the last valid settings. Correct the file and repeat
the commands. If the host is busy with a reload, edit, or terminal launch, retry
after that operation finishes.

`kade config reload --json` reports `generation` and `outcome`. The generation counts
file reads since startup, including failed reads. A request refused before a read
does not increase it. The command succeeds only for `applied`. The other outcomes
are `invalid` and `busy`.

## Check the configuration

Run these commands without opening a window. Use `actions` to find each built-in command ID and its display label. You can supply a Lua file to the other commands.

```sh
kade actions
kade config check ./config.lua
kade-desktop config check ./config.lua
kade-desktop config show ./config.lua
kade keymap ./config.lua
```

| Command | Result |
| --- | --- |
| `actions` | Lists built-in command IDs and labels. The `client` field shows which commands accept [desktop control](desktop-control.md). This command does not read the configuration. |
| `kade config check` | Validates the local file and shortcut targets. Reports host settings and whether a startup command and directory are set. Add `--json` for the path, file status, settings, and diagnostics. |
| `kade-desktop config check` | Validates the desktop configuration and shortcut targets. Reports the source or returns a nonzero exit status on error. |
| `kade-desktop config show` | Prints JSON with terminal and workspace settings, colors for both system appearances, and the names of Lua actions and panels. The output gives only the count of client control entries. |
| `keymap` | Prints global shortcuts in `bindings`, shortcuts for each mode in `modes`, and the `once` and `exclusive` flags in `mode_options`. The `show_hints` field controls key hints. |

Custom shortcuts replace conflicting defaults. A global binding of `null` passes the key to the terminal. A binding of `null` in an active mode consumes the key.

Use command IDs in shortcuts, panels and Lua results. For example, `window.new` runs **New tab**. Use `window.select 3` to select tab 3, or `pane.move_to_window 3` to move a pane there. Both accept positions 1 through 9. See [terminal input](terminal-input.md) for `terminal.scroll` arguments.

Without a path, Kade looks for `config.lua`. If this file is absent, Kade uses the built-in defaults. An explicit path must point to a Lua file. The `check`, `show`, and `keymap` commands evaluate the file and check the shortcuts. They do not run actions or render panels. An error gives a nonzero exit status.

The output uses the file and built-in startup defaults. It excludes saved view preferences, changes in an open window, and settings on other hosts. For example, a font size change with **Ctrl+=** does not change the output of `config show`.
