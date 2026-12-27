# Arrange panes

You can keep a shell next to your build log and zoom in on either one.

## Add a terminal

Focus the pane to split. Press **Cmd+Return** on macOS or **Alt+Enter** on Linux to let Kade choose the direction. For a specific position, open the [command palette](../reference/default-keymaps.md) and choose **Split pane left**, **Split pane right**, **Split pane up**, or **Split pane down**.

For a temporary shell above the layout, select **New floating terminal**. Drag the empty part of its header to move it. Drag a corner to resize it.

## Move a running shell

Drag the pane title to one of these destinations. Press **Esc** before you release the mouse button to cancel.

| Destination | Result |
| --- | --- |
| Center of another pane | The panes exchange positions. |
| Edge of another pane | The shell moves to that side. |
| Tab in the sidebar | The shell moves into that tab. |

To give the shell its own tab, choose **Move pane to new tab**.

## Make room for one pane

To zoom the focused pane, press **Cmd+Shift+Return** on macOS or **Alt+F** on Linux. Press it again to restore the layout.

For a lasting change, drag a divider or use [resize mode](../reference/default-keymaps.md#key-sequences). On Linux, you can also press **Alt+=** or **Alt+-**. Double-click a divider to center that split. Choose **Balance splits** to make all rows and columns equal again.

If the host disconnects, wait for Kade to reconnect before you edit the shared layout. You can still select and zoom panes.
