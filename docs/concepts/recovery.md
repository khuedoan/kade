# Session recovery

Suppose a build takes an hour and you need to leave in the middle of it.
Can you close your laptop?

Yes, if the build runs on a separate host that stays on.
What happens next depends on what you close.

| Action | What happens to the build |
| --- | --- |
| Close the window | The build continues on the host. |
| Close the tab | You have 60 seconds by default to undo the close before the host stops the shell. |
| Restart the host | The original process ends. Kade can restore the layout and start new shells. |

## Closing a window

The host continues to run the shell. When a desktop reconnects, Kade restores the visible screen first. Older lines can arrive later, so a search of the full history can take longer than the first redraw.

The desktop saves the identity of each terminal block and its process. When you reopen the window, Kade checks both before it sends input. If another shell has taken the same name, Kade removes the old pane from the saved view.

The client can request missing output. It cannot always tell whether a program received the last command before the connection failed. Repeating that command could run it twice. Kade pauses input so you can check the prompt.

## Closing a tab

Closing a tab removes it from all connected desktops. The host keeps its shells alive for the Undo period. It disconnects all viewers and refuses input while the tab is closed. Those shells still count toward the host limit. Undo restores the same processes. A viewer must attach again to send input.

When the deadline passes, the host stops the closed shells. A host restart also ends the Undo period.

## Restarting a host

A host can recreate the layout and start new shells in saved directories. The desktop accepts a new process for a saved block only after the host reports a new start. The block ID stays the same.

A program with a valid restart command can reopen its own saved work. Optional saved terminal text appears above a fresh prompt. The shell never receives that text as input.

See [Restore work](../how-to/restore.md) for recovery steps and [program restart](../reference/session-restore.md#program-restart) for the checks that apply to saved commands.
