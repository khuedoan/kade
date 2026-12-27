# Program activity settings

Set the activity options in `workspace` in your [Lua configuration](configuration.md). Each activity option accepts `working`, `done`, `blocked`, and `error`.

| Option | Effect | Default |
| --- | --- | --- |
| `activity_indicators` | Set a state to `false` to hide its indicators and its reports in the Activity sidebar. | All states visible. |
| `activity_animations` | Set a state to `true` to change the opacity of its visible indicator in a repeating cycle. | Static indicators. |
| `notification_states` | Set a state to `false` to prevent system notifications for that state. | Notifications for `done`, `blocked`, `error`, and `notification`. |
| `notification_sounds` | On Linux, set a state to `true` to request the sound theme's new message sound. Set a state to `false` to request silence. | The notification service uses its default sound policy. |

## Watch reports beside the terminal

Select the bell or run **Toggle Activity sidebar** in the command palette. Kade groups [program reports](program-integration.md) from local panes and connected hosts under **Blocked**, **Failed**, **Working**, and **Done**. Each pane shows its highest-priority report. Kade adds pane names or numbers to distinguish programs with the same name on a host.

Select a report to focus its pane. You can type in the terminal while the list stays open. Select **Show tabs** or the bell to return to the tab list.

The bell and each tab show the highest-priority visible state. In a narrow Mac sidebar, **More** shows the dot in place of the bell. Move the pointer over a tab or a report to read the details. A muted tab has no program indicator or sidebar report.

## Find a report

Press **Cmd+.** on macOS or **Alt+A** on Linux. Type a name, message, or state to filter the results. Search includes reports that you hid from the sidebar. Move the pointer over a result to see the program, host, session and status. In the session list, you can also point to a short label to read the full name. Select **Activity by session** or **Activity by priority** to change the order.

If Kade cannot open a pane, the search field keeps keyboard focus. If the destination window is full, close a tab in that window and try again.

## Allow alerts

Set `program_notifications = true` to allow system notifications for local and hosted panes. On macOS, use the Kade app bundle and allow notifications when macOS asks. Kade sends alerts only while the app is in the background or another host is selected. A muted tab sends no alerts. The first report after you connect sets the initial state without an alert.

After an alert, Kade skips terminal notifications and `working` or `done` alerts on that host for 10 seconds. If several programs change to `blocked` or `error` in the same report, each can alert you immediately. Kade limits each of these two alerts to one per process every 10 seconds.

Click an alert to focus the pane that sent it. Kade first looks for a window that shows that pane. If several windows show it, Kade uses the front one. If none shows it, Kade opens the tab in the most recent window for that host.

Keep at least one window connected to the host to receive its alerts. On macOS, closing the last window also clears the Dock count.

Use the `notification` key in `notification_states` or `notification_sounds` for terminal notifications. [Enable terminal notifications](terminal-input.md#enable-terminal-notifications)

This example hides the working indicator, animates the blocked indicator, and requests a sound for blocked notifications. It requests silence for terminal notifications.

```lua
return {
    workspace = {
        activity_indicators = { working = false },
        activity_animations = { blocked = true },
        program_notifications = true,
        notification_sounds = { blocked = true, notification = false },
    },
}
```
