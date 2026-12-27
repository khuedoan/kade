# Restore work

If you closed the window, reconnect to the host.
If you closed the tab, use **Undo** before the timer expires.

## The window closed or the connection failed

Open the same host and select the tab. If the pane shows **Terminal disconnected**, select **Retry**.

If Kade paused input, check the prompt before you type. Press **Ctrl+C** to cancel a partial command or **Esc** to continue. Check the result of the previous command before you run it again.

## You closed a pane, tab, or session

Select **Undo** in the notice or choose **Undo close** in the [command palette](../reference/default-keymaps.md). The default time limit is 60 seconds. For a local pane, keep the same window open.

If you closed a tab and then its session, restore the session first. Use **Undo** again for the tab. Each close has its own deadline.

If the shell exited, open a new terminal. Undo cannot restart an exited shell.

## Reconnect to a local tunnel after a host restart

Kade restores locally created `listen-tunnel` and `dial-tunnel` blocks when
workspace saving is enabled. Each block keeps its ID, session, and loopback port.
The host saves a block in its new session when you assign it. If you close a
session, use **Undo** before restart to keep its tunnels in the saved workspace.

1. Run `kade block list --session SESSION` to find the block ID.
2. Run `kade block call BLOCK endpoint` to check the port.
3. Open a new stream with `kade block stream BLOCK accept` for a listener or
   `kade block stream BLOCK connect` for a dial tunnel.

If another process holds a saved listener's port, the host logs the listener
ID, port, and error. Other sessions and services can still start. The listener
keeps its ID and port, and an `accept` stream reports the error. Free the port,
restart the host, and repeat the steps above. To remove the unavailable
listener, run `kade block close BLOCK`.

After restart, recreate blocks opened by a remote device and blocks that use
filesystem or executable providers. Check the directory before you recreate a
filesystem block because the path can now point to a different directory.

## Keep recent output across a host restart

Terminal text can contain private data. Enable this option only on a host where you want to store the text.

1. Open the host's [configuration file](../reference/configuration.md).
2. Add `restore_scrollback = true` to the `workspace` table.
3. Save the file.
4. If the host is running, run [`kade config reload`](../reference/configuration.md#reload-host-settings) on the host.

At the next clean shutdown, Kade can save recent text. See [what survives a restart](../concepts/recovery.md) and the [storage limits](../reference/session-restore.md#keep-terminal-text-after-a-clean-shutdown).
