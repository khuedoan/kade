# macOS settings

Kade Desktop reads `~/.config/kade/config.lua` on macOS unless you set
[`XDG_CONFIG_HOME`](configuration.md#file-locations). The app must see the variable when it starts.

## Inspect this Mac

```sh
kade-desktop config check
kade-desktop config show
kade keymap
```

The first command checks the file. The next two show effective settings and shortcuts.
If a reload fails, the open app keeps the last valid configuration.

| To change | Setting or control |
| --- | --- |
| Font and text size | [`terminal.font_family` and `terminal.font_size`](configuration.md#appearance). Use **Cmd+=**, **Cmd+-** and **Cmd+0** for temporary changes. |
| Launch at login | In **Settings > General**, use [**Launch at login**](desktop.md#desktop-settings). |
| Cursor and colors | [Themes, cursor and fonts](themes.md) |
| Key bindings | [`shortcuts.bindings`](configuration.md#shortcuts-and-actions). Use `cmd` for the Command key. |
| Terminal Option key | In **Settings > General**, choose **Automatic**, **Alt**, **Text**, **Left Option as Alt**, or **Right Option as Alt**. |
| Alerts | [Program activity](activity.md). For system notifications, use the [app bundle](installation.md) and allow notifications for Kade in macOS. |
| Desktop automation | [`workspace.client_control`](desktop-control.md) |
| Live interaction reports | [`workspace.report_interactions`](desktop-control.md#report-desktop-interactions), off by default |

Press **Cmd+Shift+P** to open the command palette. Use the [action ID](actions.md) in a binding.

## Use the Option key in a terminal

**Automatic** sends Alt with the U.S., ABC, and U.S. International - PC input
sources. With other input sources, Option enters layout text. For example,
**Option+5** enters `[` on a German keyboard and **Option+3** enters `#` on
a British keyboard. Use **Cmd+1** through **Cmd+9** to select tabs.

In a terminal, **Option+Left** sends **Alt+B** and **Option+Right** sends
**Alt+F**. In Bash and Zsh, these keys move the cursor by one word.
When Option sends Alt, you can also press **Option+B** and **Option+F**.

Your [shortcut bindings](configuration.md#shortcuts-and-actions) take priority.
If you bind `alt+5` to a command, **Option+5** runs that command.
See [Mac shortcuts](default-keymaps.md#mac-shortcuts) for the defaults.

Select **Alt** to send Alt chords with any input source. Select **Text** to use
layout text with any input source. Select **Left Option as Alt** or **Right
Option as Alt** to use Alt on one side and layout text on the other. A chord
with both Option keys sends Alt. If the event supplies no side, Kade uses
**Automatic** for that chord.

Select **Use Lua setting** to restore the configured value. Select **Save** to
apply the change. In Lua, set `terminal.option_key` to `"automatic"`, `"alt"`,
`"text"`, `"left_alt"`, or `"right_alt"`. The default is `"automatic"`.
This setting applies to typing in a terminal pane.

## Dock and menu bar

Control-click Kade in the Dock to bring a window forward, toggle the quick terminal,
create a tab or session, or add and manage machines. Set `workspace.macos_icon`
to `"dock"` (default), `"menu_bar"` or `"both"`. Menu bar mode removes Kade from
the Dock and Cmd+Tab. The terminal icon in the menu bar opens the same commands.

Set `workspace.macos_activity_badge = true` to show a count on the Dock icon.
Kade counts blocked and failed programs on connected hosts. A program that
appears in two windows counts once. Muted tabs do not count.

To include finished programs, set `workspace.badge_states = { done = true }`.
The other states keep their defaults. The badge works independently of
system notifications. It is off by default.

## Global keyboard shortcuts

Global shortcuts work while another app is active. They are off by default.

```lua
return {
    workspace = {
        macos_icon = "both",
        toggle_visibility_shortcut = "ctrl+cmd+k",
        quick_terminal_shortcut = "ctrl+cmd+t",
    },
}
```

Use one key with Cmd, Ctrl or Alt. The two shortcuts must be different.
Save the file to apply changes. Remove a setting to release its shortcut.
If another app owns a shortcut, Kade keeps the last working settings.

## Links

To get a session link, right-click the session name in the Kade sidebar and
select **Copy session link**. Open the link to select that session in Kade.
Keep the machine open in Kade. For a remote machine, use a saved machine.
The link stays valid if you rename the session. Copy a new link after the host
restarts. Session links only change what Kade shows.

## Requests from terminal programs

When a program in a local terminal asks for access, macOS can show Kade as
the requester. For example, a command can ask to add a calendar event, use
the microphone, record system audio, or control another app. Approve access
only if you expect the command to use that resource. To review or change a
decision, open **System Settings → Privacy & Security** and select the resource.
