# Terminal input

Use the command palette or a [shortcut](configuration.md#shortcuts-and-actions) to scroll the focused terminal. Use your operating system's input method to compose text in the terminal.

## Copy from a terminal program

A program such as Neovim can copy UTF-8 text to your computer with OSC 52. Kade accepts up to 16 KiB from the focused terminal in the active window. It ignores read requests from all programs and writes from background panes. Reconnecting or replaying output does not repeat a copy.

## Paste text or an image

Use **Ctrl+Shift+V** to paste on Linux. If the text can run commands immediately, Kade asks for confirmation. Press **Ctrl+Enter** to paste the original text or **Esc** to cancel. When a program enables bracketed paste, you can paste several lines without a prompt. Kade still asks if the text can end bracketed paste.

For a local terminal or a host on a local Unix socket, Kade saves a clipboard image in a private temporary file and inserts its quoted path. The file stays available until you quit the desktop app. For an Iroh host, Kade [uploads the image](remote-access.md#insert-a-file).

## Scroll the terminal

Use a trackpad to move through terminal history by pixels. A line can be partly visible at the top or bottom of the pane. You can select its text and open its links. A horizontal swipe can show or hide the sidebar.

Move the pointer to the right edge of the pane to show the scroll bar. Drag the bar to move through long output. Drag it to the bottom to follow new output.

If a program such as Neovim accepts wheel input, Kade sends whole steps to that program. Hold **Shift** to scroll local history when it is available.

Use these commands to scroll by whole rows.

| Command | Movement |
| --- | --- |
| **Scroll up one line** | One line toward older output. |
| **Scroll down one line** | One line toward newer output. |
| **Scroll up half a page** | Half of the visible terminal rows toward older output. |
| **Scroll down half a page** | Half of the visible terminal rows toward newer output. |

To bind **Ctrl+Up** to **Scroll up one line**, add `["ctrl+up"] = "terminal.scroll -1 lines"` to `shortcuts.bindings`.

For a custom distance, use a signed number in the shortcut command. Negative numbers move toward older output. Use a nonzero integer for lines or a nonzero fraction from −1 to 1 for pages. The desktop rounds a fraction to the nearest whole row, with a minimum of one row.

```lua
return {
    shortcuts = {
        bindings = {
            ["ctrl+up"] = "terminal.scroll -3 lines",
            ["ctrl+down"] = "terminal.scroll 3 lines",
            ["alt+pageup"] = "terminal.scroll -0.25 pages",
            ["alt+pagedown"] = "terminal.scroll 0.25 pages",
        },
    },
}
```

## Bind logical and physical keys

A logical binding such as `ctrl+q` follows the key name from the active layout.
A position binding such as `ctrl+physical:16` uses the same key on macOS and
Linux with Wayland. Position 16 is **Q** on a US keyboard. On a French AZERTY
keyboard it is **A**. Both systems use the decimal
[Linux evdev code](https://github.com/torvalds/linux/blob/master/include/uapi/linux/input-event-codes.h).
To find a position, [record the shortcut in Settings](../how-to/configure.md#record-a-desktop-shortcut).

You can mix positions and names in a sequence, such as `ctrl+physical:16 > up`.
The active mode has priority. In the same mode, a position takes priority over
a key name. A position uses the modifiers you held before the layout applied
Shift. For example, `shift+physical:2` uses **Shift** and the US **1** key.

Kade checks only key events in its focused window. If the system supplies no
known position, only the logical shortcut can match. Text from an input method
does not trigger a position binding.

## Use media keys

On Linux with Wayland, you can bind `media_play`, `media_pause`, `media_play_pause`, `media_stop`, `media_fast_forward`, `media_rewind`, `media_next`, `media_previous`, `media_record`, `volume_down`, `volume_up`, and `volume_mute`. For example, add `media_next = "window.next"` to your bindings.

Your desktop can reserve a media key for a system action. Kade can use the keys that Wayland delivers to its window. An unbound media key goes to the terminal when the application has enabled Kitty keyboard mode.

## Compose text

Kade shows the marked text and its selection at the terminal cursor while the input method composes it. While you compose text, moving the pointer over another pane does not change focus. Closing the pane or losing the connection cancels a pending accent. When you confirm the text, Kade sends the result to the focused terminal. Kade uses a text-only event when the terminal application requests all Kitty key events with associated text. In other keyboard modes, Kade sends the committed text as UTF-8.

If the host reports line input with echo off, Kade hides the pending text until you accept or cancel it. A silent mode change can take 200 ms plus connection delay to reach the desktop. This check does not cover raw input. The operating system controls the input method's candidate window.

## Enable terminal notifications

Set [`workspace.program_notifications = true`](activity.md) to allow system notifications. Kade shows OSC 9 and OSC 777 requests when Kade is in the background or the active window shows another host. The host sends new requests through the activity stream, even when the pane has no viewer. Reconnecting does not replay old requests. A muted tab sends no notifications. Kade skips terminal notifications for [10 seconds after each alert on that host](activity.md#allow-alerts). Select a terminal notification to open its pane. If you close the first window, another open window on that host can still handle the notification. If another process now uses that name, the notification has no effect.

Set `workspace.notification_states.notification = false` to disable OSC 9 and OSC 777 notices. To request silence, set `workspace.notification_sounds.notification = false`. [Program activity settings](activity.md)
