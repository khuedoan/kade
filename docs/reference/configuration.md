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

## Appearance

See [pane and font settings](appearance.md), [terminal input](terminal-input.md), and [program activity](activity.md) for more options.

Kade measures cell dimensions, padding, and sidebar width in logical pixels.

| Lua field | Effect |
| --- | --- |
| `terminal.font_family` | Set the monospace font. The Mac default is Menlo. Use an installed font. |
| `terminal.font_size` | Set a whole number from 8 to 40. The default is 12 points. On macOS, Kade draws Menlo at 11.75 points in a 7 by 14 cell. Zoom uses 12 as the starting point. An explicit font size or family disables this adjustment. |
| `terminal.cell_width`, `terminal.line_height` | Set each dimension from 1 to 120. If you omit them, Kade scales the cells with the font size. |
| `terminal.padding_x`, `terminal.padding_y` | Set the horizontal and vertical space around terminal content from 0 to 120 per side. The default is 8. In standard mode, the default space below a pane header is 5. A floating pane with a header uses the same space below the terminal. |
| `workspace.compact` | Reduce pane spacing and hide docked pane headers by default. |
| `workspace.dim_unfocused` | Dim unfocused panes in a split. The default is `true`. |
| `workspace.inactive_content_opacity` | Set the opacity of text, images, and colored cells in unfocused panes from 0 to 1. |
| `workspace.inactive_background_opacity` | Set the opacity of the terminal background in unfocused panes from 0 to 1. At 0, the sidebar color shows through. |
| `workspace.pane_headers` | Show or hide docked pane headers. Floating panes keep their headers for dragging. |
| `workspace.pane_headers_when_sidebar_hidden` | Set pane header visibility when you hide the sidebar. |
| `workspace.sidebar_open` | Set the initial sidebar state. |
| `workspace.sidebar_width` | Set the initial width to an integer from 160 to 480. The default is 240. See [Resize the sidebar](#resize-the-sidebar). |
| `workspace.sidebar_swipe` | Enable or disable the desktop trackpad gesture for the sidebar. |
| `workspace.reveal_toolbar_on_hover` | Set when desktop edge controls appear. |

Both opacity settings require `dim_unfocused = true`. A value of `0` is transparent and `1` is opaque. If you set only one value, Kade uses `1` for the other. Omit both to use the standard dimming effect.

The default dark theme uses neutral grays on all platforms. [Set the theme, cursor, and terminal font](themes.md). Use **Toggle Focus Mode** on desktop to show one terminal across the window.

### Resize the sidebar

Drag the inside edge of the left or right sidebar. All hosts in the window use the same width. Kade saves the width when you release the mouse button. Press **Escape** during a drag to keep the previous width. Double-click the edge to return to 240 logical pixels.

If you set `workspace.sidebar_width`, Kade uses that value on startup and when you double-click the edge. You can still drag the edge. This change applies only to the current window. Remove the setting to use the last saved width again.

If the window is too narrow, Kade reduces the sidebar width to leave at least 480 logical pixels for the workspace. The sidebar returns to your preferred width when space permits.

## Workspace behavior

| Lua field | Effect |
| --- | --- |
| `terminal.initial_directory` | Set the default absolute directory for new shells on this machine. Kade uses it for new sessions and when a tab or split cannot inherit a directory. An explicit folder choice takes priority. |
| `terminal.startup_command` | Set the executable and arguments for new local terminals, for example `{ "fish", "-l" }`. On macOS, Kade starts the default shell as a login shell. If you set a command, Kade uses the exact arguments you give. |
| `workspace.last_tab_action` | When no local tab has a live pane, keep an empty tab (`"keep_empty"`, the default), start the default shell (`"new_terminal"`), or close the local view (`"close"`). |
| `workspace.focus_previous_on_exit` | Return to the previous live pane in the current session when the focused pane exits. The default is `false`. |
| `workspace.tab_title` | Use `"automatic"` (default), `"name"`, `"pane"`, or `"program"` for generated tab labels. An explicit tab name takes priority. |
| `workspace.auto_balance_splits` | Give new columns equal widths and new rows equal heights. Manual divider positions stay fixed. Set this to `false` to split only the selected pane in half. Use the host setting for host tabs and the desktop setting for detached terminals. The default is `true`. |
| `workspace.sidebar_position` | Put the sidebar on the left (`"left"`, the default) or right (`"right"`). |
| `workspace.reveal_header_on_hover` | Show a hidden header over a pane when the pointer enters. The terminal keeps its size. The default is `false`. |
| `workspace.report_interactions` | Send [interaction events](desktop-control.md#report-desktop-interactions) to hosts with client control. The default is `false`. |
| `workspace.focus_follows_mouse` | Set to `true` to focus a pane when the pointer moves over its terminal in the active window. Dragging keeps the current focus. The default is `false`. |
| `workspace.copy_on_select` | Set to `true` to copy selected terminal text when you release the mouse button. In Copy Mode, press **Y** to copy. The default is `false`. |
| `workspace.close_confirmation` | Choose when the desktop asks before closing panes, tabs, and sessions. Use `"automatic"` (default), `"always"`, or `"never"`. |
| `workspace.undo_seconds` | Set the [Undo period](session-restore.md#set-the-undo-period) to an integer from 0 to 300 seconds. The default is 60. Use 0 to disable Undo. |
| `workspace.restore_scrollback` | [Save recent terminal text on clean shutdown](session-restore.md#keep-terminal-text-after-a-clean-shutdown). Disabled by default. |
| `workspace.program_notifications` | Enable desktop system notifications for changes to host program status. |
| `workspace.notification_states` | Choose which states can send notifications when enabled. The defaults are `{ working = false, blocked = true, error = true, done = true, notification = true }`. |
| `workspace.macos_activity_badge` | Show a count of programs on the [Dock icon](mac-settings.md#dock-and-menu-bar). The default is `false`. |
| `workspace.badge_states` | Choose the states that count on the Dock icon. The defaults are `{ working = false, blocked = true, error = true, done = false }`. |
| `workspace.activity_group` | Set the initial order of [Activity search results](activity.md) to `"priority"` (default) or `"session"`. The sidebar groups reports by state. |
| `workspace.client_control` | [Allow selected hosts to send desktop requests](desktop-control.md). Disabled by default. |

Choose **Filter sidebar** to search by host or tab. Press **Enter** or click the terminal to keep the filter and type in the terminal. While editing, press **Esc** to clear it. Drag a host header onto another host to reorder them. The desktop saves the order and remembers which host and session groups you collapse.

Set `close_confirmation` in **Settings → General → Confirm before closing** or in Lua.
The Settings choice overrides Lua. Select **Use Lua setting** to remove the override.

**Automatic** asks when the host reports a foreground executable other than a
common shell, such as Bash, Zsh, or Fish. The host can only sample the foreground
process group leader. Background jobs, shell built-ins, and jobs without a
verified sample can go undetected. Use **Always** to ask even when the host
cannot identify a job.

Set `undo_seconds` on the desktop for local panes. For shared panes, tabs, and sessions, set it on the host and run `kade config reload`.

## Shortcuts and actions

Use `ctrl`, `alt`, `shift`, and `super` or `cmd` for modifiers. Join chords with `>` to make a sequence. Each chord has a 1.5-second wait for the next chord. Press **Esc** to cancel. Use `false` for a global chord to send it to the terminal.

Kade shows the next keys and their actions when you start a sequence or enter a shortcut mode. With the example above, press **Ctrl+B**, then **T** for **New tab**. Use **Ctrl+B**, then **N** or **P** to switch [sessions](desktop.md#tabs-and-sessions). Set `shortcuts.show_hints = false` to hide the list. The mode name or wait message stays visible.

Use **Select all scrollback** to select all text in the focused terminal, including the visible screen and earlier lines that Kade has loaded. Press **Ctrl+Shift+A** on Linux or **Cmd+A** on macOS. Then press **Ctrl+Shift+C** or **Cmd+C** to copy. You can bind the command to another key in Lua.

Use `mode.enter resize` to enter the `resize` mode. An active mode can enter another mode. If a sequence is in progress, **Esc** cancels only that sequence. Press **Esc** again to return to the previous mode, unless the mode binds **Esc** to another action. You can also run `mode.exit`. Use `mode.exit_all` to leave every mode. Set `once = true` to leave a mode after it runs one command. Set `exclusive = false` to let keys fall through to earlier modes and normal shortcuts.

Choose a Lua action by name in the desktop command palette. You can also bind a shortcut to its name. Kade passes a table with `pane` and `host` when available. Return `{ send = "text" }` to send bytes to the terminal. Include `\r` to submit a shell command. Return `{ command = "window.new" }` to run a Kade command. Return no value for an action with no effect.

Use [`kade action`](cli.md#run-a-named-action) to run a named action with string, integer, or boolean arguments.

Use `kade lua` for standalone workspace scripts. [Linux CLI guide](cli.md)

## Ask for input in a desktop action

Define `args` and a `run` function in your action. Kade asks for each required argument in alphabetical order by name. A choice list always opens a picker. Its default sets the initial selection. For other arguments with a default, set `prompt`, `placeholder`, or `confirm` to ask for a value. Otherwise, Kade uses the default. The function receives typed values in `ctx.args`.

This example inserts a note in the focused terminal. It does not press **Enter** in the terminal.

```lua
return {
    actions = {
        ["Insert note"] = {
            args = {
                kind = {
                    type = "string",
                    prompt = "Choose a label",
                    choices = { "TODO", "FIXME" },
                },
                text = { type = "string", prompt = "Enter the note" },
            },
            confirm = "Insert the note in this terminal?",
            run = function(ctx)
                return { send = "# " .. ctx.args.kind .. " " .. ctx.args.text }
            end,
        },
    },
}
```

In the [command palette](default-keymaps.md), select **Insert note**. Type to filter choices or use the arrow keys. Press **Enter** to accept a value. The optional `confirm` field adds a final question with **Cancel** selected. Select **Confirm** to run the action. Press **Esc** at any step to cancel without running the function. A successful configuration reload also cancels an open prompt.

A string argument can have 1 to 2,000 distinct `choices`. Each choice can be a string or an [item with an ID, title, subtitle, detail, and icon](desktop-control.md#show-a-picker). For a single choice, set `default` to a choice ID. For an integer, enter a signed 64-bit number. For a boolean, select `true` or `false`. Prompt labels and each choice must fit on one line and use at most 256 UTF-8 bytes.

The [CLI](cli.md#run-a-named-action) validates the same argument types and choices. It uses supplied values and defaults and skips desktop prompts and confirmation.

Use `placeholder` for the text in an empty field and `confirm` for the button label. The action's own `confirm` still asks a separate question. On a choice argument, use `value` for the initial filter. The initial filter and any default shown in a text field must fit on one line of up to 1,024 UTF-8 bytes.

- With `multiple = true`, set `selected = true` on each initial choice. Press **Enter** to change one selection. Press **Ctrl+Enter** or **Cmd+Enter** to submit. The argument is an array of IDs in the original order. For the CLI, pass a JSON array such as `'checks=["code","tests"]'`.
- With `allow_other = true`, select **Use typed text** to supply a string outside the list. The action receives a string in both cases. You cannot combine this option with `multiple`.

## Build a panel

The [workspace monitor example](https://github.com/khuedoan/kade/blob/master/crates/desktop/examples/workspace.lua) shows panes across hosts. It includes a table, a progress bar, a collapsible tree, and a button that opens a picker. Merge the example into `config.lua`. Press **Alt+E** or select **Workspace monitor** in the command palette.

Use **Up** and **Down** to select a control. Press **Enter** to use it. Press **Esc** to return to the terminal. A docked panel stays open. In a narrow window, the panel closes so you can see the terminal. You can also click a control or a pane. Use the panel command again or click **×** to close it.

This smaller example opens at startup and lists panes that need input.

```lua
return {
    panels = {
        ["Waiting for input"] = {
            open = true,
            width = 320,
            render = function(ctx)
                local rows = {}
                for i = 1, #ctx.panes do
                    local p = ctx.panes[i]
                    if p.activity == "blocked" then
                        rows[#rows + 1] = {
                            type = "button",
                            text = p.host .. " · " .. p.label,
                            focus = p.key,
                        }
                    end
                end
                if #rows == 0 then
                    rows[1] = { type = "text", text = "No panes need input." }
                end
                return rows
            end,
        },
    },
}
```

Define panels in the desktop configuration. Each name must be unique across panels, built-in commands, and Lua actions. Bind the name to a shortcut or find it in the palette. One panel can be open at a time. Use `open = true` on one panel to open it at startup. The default width is 320 logical pixels. Set `width` from 200 to 600. Kade reduces the width to leave room for the terminal. If the panel cannot fit beside the terminal, it stays closed at startup. Use its shortcut or the palette to open it over the terminal. Focus Mode hides the panel.

Kade calls `render(ctx)` when the panel opens, after a Lua action, and when the data changes. It checks the data twice a second while the panel is visible. The function uses the same Lua environment as the actions on that host. Keep it free of side effects. A host script cannot install a panel.

- `ctx.host` is the active host name. `ctx.pane` is the focused terminal ID, if present.
- `ctx.panes` contains panes in the window and other panes in the connected host catalogs. Each entry has `host`, `tab`, `pane`, `label`, `activity`, `detail`, `focused`, and `key`. To focus a pane, return its `key` from the current render call. The key identifies a single process in a window. A new process can use the same name.
- Activity can be `idle`, `working`, `blocked`, `done`, `error`, `connecting`, `busy`, or `disconnected`. A pane with no report can be idle.

Return an array of rows. The panel can contain up to 256 rows, including table headers and hidden children. Use a single line of up to 512 UTF-8 bytes for each text field.

| Row `type` | Fields |
| --- | --- |
| `heading`, `text` | `text` |
| `button` | `text` and either `action` (a command or Lua action name) or `focus` (a pane key) |
| `progress` | `text` and an integer `value` from 0 to 100 |
| `tree` | A unique `id`, `text`, and an array of `children`. Nest up to six levels. |
| `table` | `columns` is an array of one to eight headings. Each entry in `rows` has a `cells` array of the same length. It can also have `action` or `focus`. |
