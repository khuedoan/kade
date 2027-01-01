# Desktop commands and behavior

## Desktop settings

Choose **Settings** in the command palette. Use **Search settings** to find a control.

In **General**, use **Launch at login** to open the Kade desktop when you sign in.
A change takes effect immediately for your account. For server startup, use
[`kade server`](cli.md#run-workspace-commands).

- On macOS 13 or later, open the installed Kade app. If you see **Pending**, allow Kade in **System Settings > General > Login Items**.
- On Linux, Kade uses `dev.kade.desktop-launch-at-login.desktop` in the user XDG autostart directory.

If Kade reports an existing entry after you move the executable, check the entry in your system startup settings.
Remove the old entry before you enable launch at login again.

In **Cursor**, select an **Effect** and **Motion** to try them in the terminal preview.
Select **Save** to apply the draft to your terminals. Select **Discard draft** to restore the last saved settings.
**Reset cursor** removes the desktop overrides when you save. Kade then uses the values in
[`config.lua`](appearance.md#cursor-effects) or the defaults.

## Updates

On Linux and macOS, choose **Check for updates** in the command palette.
A signed release package can check its built-in feed. Use **Enable updates**
for a supported source package. You approve each install
and rollback. **Copy CLI path** gives you the path to the selected CLI.
See [Update the desktop and CLI](../how-to/update-desktop.md).

## Project shortcuts

Press **Cmd+;** on macOS or **Alt+;** on other systems. Then press **P** and one of these keys.

| Key | Action |
| --- | --- |
| **P** | Select a named session. |
| **N** | Create a named session. |
| **W** | Open a terminal in a Git worktree of the focused repository. Git must be available on the machine that runs the shell. |
| **A** | Show reported program activity for the current project. |

## Get started

Press **Cmd+Shift+P** on macOS or **Alt+P** on Linux to open the command palette. Choose **Getting started**. Select a task to open a tab, split a pane, preview a file, or connect to a host.

To see which agents Kade can configure, choose **Check coding agent setup**. Paste the copied command into a shell on the machine where you run the agents. The command lists the proposed changes. [Install agent hooks](cli.md#set-up-coding-agents)

When you connect to a machine for the first time, wait for the terminal screen before you type. Kade can hold early keystrokes for a new first local shell or a saved pane. It sends them only after it confirms the terminal. If Kade shows **Startup input discarded**, wait for the screen, check the machine and pane, press **Esc**, and retype the full command. This keeps part of a command from going to the wrong shell.

Use **Toggle quick terminal** to open a scratch terminal on the active host. Run the command again to return to your work. The scratch shell keeps running. You can bind the command to a [shortcut](configuration.md#shortcuts-and-actions) inside Kade.

Use **Move pane to new tab** to give a running program its own tab.

Drag the edge between the sidebar and the terminal to resize the sidebar. The panes resize as you drag. Press **Escape** to cancel. Double-click the edge to restore the [configured width](configuration.md#resize-the-sidebar) or the default width.

Choose **New window** in the command palette for another view of the current machines. On macOS, you can also use **File > New Window** or press **Shift+Cmd+N**. Both windows use the same host connections and tabs. To start a shell, use **New tab**.

For a second view of one hosted tab, select **Open tab in new window**. You can also drag a hosted tab from the sidebar and release it outside the window. If you close the first window, the other window takes over notifications and host commands.

Select **New floating terminal** to start a shell above the docked panes. Split a floating pane to keep the new shell in the same group. Drag the divider to change the split.

Drag the empty part of a floating header or drag along an edge to move the group. Drag across an edge or use a corner to resize it. Double-click the header to zoom the pane. Double-click it again to restore the layout.

You can move, resize, minimize, restore, or dock the whole group. **Minimize all floating panes** hides every group. Connected clients share the positions, sizes, stacking order, and minimized state of hosted groups. If the host disconnects, Kade keeps the last shared layout and pauses group edits until it reconnects. A tab can have up to 12 floating panes. Keep at least one pane docked.

**Next pane** visits tiled panes first, then visible floating groups from back to front. **Previous pane** uses the reverse order. Both commands wrap at the end of the order. They skip minimized groups and keep the order of floating groups. If the current pane is zoomed, the new pane stays zoomed.

Select **Tab overview** in the command palette. On Linux, you can also press **Alt+G**. Move with the arrow keys. Press **Space** or use **Ctrl+click** to select several tabs. Press **M** to mute the selection or unmute it if all selected tabs are muted. Press **R** to mark them as read or **U** to mark them as unread.

Drag a selected tab or press **Alt+Left** or **Alt+Right** to move the group. Kade keeps the tabs in their original order. Press **S** to move them to a session. Press **Delete** or **X** to close the group. Use **Undo close** to restore the group before the [Undo period](session-restore.md#set-the-undo-period) ends.

## Window behavior

See [default keymaps](default-keymaps.md) for shortcuts and key sequences.

Start Kade without host flags to reopen your workspace windows. Kade restores up to 16 windows, with the most recently used windows first in the list. The limit is 128 machine entries across these windows. Kade saves each window's size, position, full screen mode, selected machine and tab, session filter, and sidebar settings.

Two windows on the same machine share mute and unread marks. Closing a tab clears its marks. Undo restores the tab with both marks off. Each window keeps its own tab selection. A host focus command such as `kade window focus` selects the tab in the most recently active window for that machine.

If the previous display is missing, Kade fits the window on the main display. The window manager can change the position or prevent full screen mode. Close a window to remove it from the list. If you close all windows, Kade uses the last window's size and machines when you open a window again.

On macOS, Kade stays open when you close the last window. Alerts and the Dock count stop until you open a workspace again. Click the Kade icon in the Dock or choose **Show Kade** from the menu bar icon to open a window again. Choose **Quit Kade** or press **Cmd+Q** to stop the app.

Use **Undo** before the close message disappears to restore a tab with its splits. If you type `exit` in the shell, that process ends and you cannot restore it with Undo.

On macOS, the window controls share a row with the sidebar or the first pane. Press **Cmd+/** to hide or show the sidebar. Drag an empty part of the top row to move the window.

**Split pane best fit** opens a pane on the right when the focused pane is square or wider than it is tall. It opens a pane below when the focused pane is taller. If you zoomed the pane, Kade uses its size after zoom ends.

At 720 logical pixels or wider, the sidebar lists tabs and highlights the active tab. Move the pointer over a tab to see its full title, directory, and current program status. [Drag the inner edge](configuration.md#resize-the-sidebar) to resize the sidebar. The pane headers show names and actions. Click a pane to focus it. You can also [set focus to follow the pointer](configuration.md#workspace-behavior).

Below 720 logical pixels, the window shows the active pane and a pane switcher at the bottom. Click the tab name in the toolbar to open the tab picker. Drag the name sideways to switch tabs. To choose a pane in the current tab, press **Cmd+P** on macOS or **Alt+O** on Linux. Kade keeps the split proportions when you widen the window. The sidebar shortcut has no effect in this layout outside Focus Mode.

Open the same host to restore your tabs, split sizes, and focus. The first terminal is named `main`. Type `exit` to close its pane. Kade closes a tab when its last pane exits. The last tab stays open with a **New terminal** button.

When you reconnect, Kade restores the visible terminal before it loads older scrollback. A client that still has its terminal state can request only the missed output and size changes. The host sends a new snapshot if the shell changed or the missing frames are outside the retained history.

If the pane shows **Terminal disconnected**, click **Retry**. You can also choose **Retry terminal connection** in the command palette.

## Tabs and sessions

Use **+** in the tab picker to open a shell in a new tab. Kade names the tab automatically.

Right-click a tab in the sidebar or the tab picker to open its menu. You can mute, unmute or mark a tab as read or unread on another machine. Your next keystrokes go to the same shell. This also applies if you press **Escape** or click outside the menu.

To close a tab, move the pointer over its sidebar row and click **×**. You can also middle-click the row in the sidebar or the tab picker. Release outside the button or row to cancel. The same confirmation and Undo settings apply as for **Close tab**.

To change the order, show all tabs and clear the search field. Drag a tab onto another row in the same session on the same machine. If the machine rejects the change, Kade shows the reason in the current window. You can also use **Move tab earlier** or **Move tab later** in the command palette.

Drag the divider between panes to resize them. The terminals you control get their new sizes as you drag. This also works for a restored split before you click it. A divider snaps to the center of its own split. Double-click a divider to center only that split. Hold **Option** on macOS or **Alt** on Linux to position it near the center without snapping. Release the mouse button to save the layout. Press **Escape** during the drag to restore the previous sizes.

On macOS, press **Cmd+;**, then **W** and **R** to enter [resize mode](default-keymaps.md#key-sequences). On Linux, press **Alt+=** to grow the focused pane or **Alt+-** to shrink it. Each step moves the nearest divider by 5% of the split. The keyboard, pointer and accessibility controls use the same limits. When space permits, each pane keeps at least 20 columns and five rows.

The host saves the ratio between the panes. Other devices use the same ratio. If the window has the same size, the divider returns to the same pixel.

By default, new columns have equal widths and new rows have equal heights. A divider that you move stays at its selected position. Choose **Balance splits** to make all the columns and rows equal again. Clients that show the same session share its active window and focused block.

**New tab** starts a shell in the current directory of the focused terminal on the host. For example, after you run `cd ~/Projects/kade`, press **Cmd+T** on macOS or **Alt+T** on Linux to open another shell there. **New session** starts in the host's default directory. You can set this directory with [`terminal.initial_directory`](configuration.md).

The tab appears in the regular tab picker on every connected device. Select it to use the same shell. The host saves the tab name, order, and split sizes and shares changes with connected devices. Use **Switch tab** to open a tab from the host. The desktop pane picker lists individual terminals on the host.

If the host disconnects, you can still select and zoom existing panes. Wait for Kade to reconnect and confirm the tab before you rename it, split a pane, move a pane, or change the shared layout. This also applies when you open Kade offline.

The sidebar shows the session name even when a machine has only one session. An automatic tab title follows the focused pane. If no pane label, terminal title or program name is available, Kade uses the last part of the reported working directory. Without this information, it keeps the stored tab name. **Rename tab** overrides automatic titles. A name such as **Tab 2** stays fixed when you set it yourself. The rename field shows the current title as a hint. Type a replacement, or press **Enter** with an empty field to select **Restore Default Title**. For hosted tabs, the server must support this action.

Click **Filter** at the bottom of the sidebar to search. Click the icon on its left to choose **All machines**, **Online machines**, or a specific machine. Click a checkbox to change one machine without clearing the others. These filters apply to tabs and activity. They do not change the active shell.

Choose **New session** in the command palette. On a Mac, you can also press **Cmd+N**. Enter a name or press **Enter** for an automatic name. The new session opens with one tab.

- Click a session name to hide or show its tabs. Click **+** beside the name to add a tab to that session.
- Right-click a session name to rename or move the session. Opening the menu or canceling a close keeps you on the current machine.
- Choose **Open tab** to switch to a tab on another machine. **Rename tab** and **Move to session** select that machine without opening the tab first. **Close tab** keeps you on the current machine. If a close fails, the message identifies the machine. Click **Undo** in the message or choose **Undo close** to restore the tab and switch to its machine. Both actions use the close shown in the message.
- Clear the search field before you drag a tab. Drop it on another tab in the same session to change the order. Drop it on a session name on the same machine to move it there. An empty session can receive a tab.
- Choose **Switch session** to select a session or return to **All tabs**. On macOS, press **Cmd+;**, then **P** twice. On Linux, press **Alt+M**. A check mark shows the current filter. The dot beside a session name shows its highest-priority visible program status.
- If hosts have the same name, look for the number or the first eight characters of the host ID before the name. Type the prefix in the search field to select one host.

If you close the last tab in a selected session, the session stays empty while other sessions have tabs. Open a tab or select another session. Kade discards input that could go to another session during the close. When the last local pane closes, [`workspace.last_tab_action`](configuration.md) controls what happens next. A tab with a live pane counts even if you never opened it in this window.

The picker lists sessions on connected hosts first. It adds sessions from saved hosts as they respond. You can select a session while the search continues. Press **Escape** to stop the search and close the picker.

You can combine words in the host and session names. For example, `release build` finds the **Release** session on **Build server**. The sidebar, tab picker, tab shortcuts, and new tabs use the selected session. Kade remembers the selection when you restart the desktop.

If the current host has at least two sessions, open the command palette and choose **Next session** or **Previous session**. The order wraps at both ends. Kade returns to the last pane you used in the session, if available.

To move the active tab, choose **Move tab to next session** or **Move tab to previous session**. The shells keep running. To choose a destination by name, use **Move tab to session**. Select **No session** to remove the tab from its group.

On a remote host, choose **Close session** to hide the selected session and its tabs on all devices. By default, you have 60 seconds to [undo the close](session-restore.md#close-and-restore-a-session). Use **Remove empty session** to delete an empty session. For a local session, wait until the option to undo the last close expires.

Use `kade window new --session NAME --cwd DIR -- COMMAND` to create a tab in a session and start a command. Use `kade window list --session NAME` to list its tabs. Both commands also accept a session ID.

Use **Move session up** or **Move session down** to change the selected session's position. From the CLI, run `kade session order NAME --before NAME`. Omit `--before` to move the session to the end. The host saves the order for all clients. On a remote host, tabs in different sessions can use the same name. Local tab names must be unique across all sessions.

From a terminal in a host tab, run `kade window split` to split beside the current pane. Add `down` for a vertical split. Run `kade window new` to create a tab in the current terminal's session. Add `--no-session` to create a tab outside it.

Run `kade lua SCRIPT [ARG...]` to automate the workspace with Lua 5.4. Use `-` to read the script from standard input or `-e CODE` to run inline code. Scripts use the workspace selected by `KADE_SOCKET` and receive their arguments in `kade.args`. In a hosted pane, `kade.whoami().block` gives its stable block ID. Use `kade.catalog()` to read the current workspace and `kade.events()` to get an iterator that waits for workspace updates. Pass a workspace command table to `kade.request()`. It returns `records`, raw `output`, and an exit `code`.

```lua
for _, session in ipairs(kade.request({op = "session.list"}).records) do
    print(session.name)
end
```

## Pane control and layout

When several clients view a pane, choose **Request pane control** to wait for a turn. You can request a turn from the command palette while the pane connects. Kade waits for the first screen before it sends the request. Choose **Release pane control** to cancel it. Choose **Take pane control** to take over immediately. The client with control sets the terminal size and sends input. If no client has control, the host uses the size of the first ready view. This does not give that view control of input. Choose **Release pane control** to let a waiting client take over. A temporary disconnect preserves your claim unless another client takes control explicitly.

Choose **Go to directory** to browse folders on the current host. Enter a name to filter the list or enter an absolute path or `~` to go to a folder. Select **Open terminal here** to start a tab in that directory.

Select **…** in a pane header to split, zoom, move, or rename that pane. Select **More actions…** or start typing to search all pane actions. To split to the left or above, search for **Split pane left** or **Split pane up**. Use **Rename pane** to set a label. **Minimize floating pane** hides the pane and **Restore floating pane** returns it to its previous position.

Drag a pane title to move the pane. You can also drag the space between the title and the buttons in a docked pane. The empty area in the top row moves the window. Use the title or its icon to move a top pane.

To drag from inside the terminal, hold **Cmd** on macOS or **Super** on Linux. The highlight shows where the pane will go. Press **Esc** before you release the mouse button to cancel.

- Drop on the center of another pane to swap their positions.
- Drop near an edge to place the pane on that side.
- Drop on a tab in the sidebar to move the pane to that tab.

To move a floating pane without docking it, drag the empty part of its header. You can also hold **Ctrl+Cmd** on macOS or **Ctrl+Super** on Linux and drag inside it. Drag any edge or corner to resize it. To dock it, drag its title to an edge of a pane in the main layout. The shell keeps running.

On a workspace host, **Close other panes** keeps the focused pane in the current tab. **Close other tabs**, **Close tabs to the left**, and **Close tabs to the right** apply to all host tabs in the same session, including tabs that you have not opened in this window.

Choose **Close pane** to close the focused pane or **Close tab** to close an entire host tab. One **Undo** restores all live shells from a group of panes that you closed together. If you change a tab's layout while its pane is closed, Undo keeps those changes. Kade stops the closed shells when the [Undo period](session-restore.md#set-the-undo-period) ends. The default is 60 seconds. Set `workspace.undo_seconds = 0` to disable Undo.

Use **Confirm before closing** in **Settings → General** to set when Kade asks
before it closes a pane, tab, or session. The default is **Automatic**.
The review shows the running programs that the host can identify.
Select **Go to pane** to open an affected pane and leave the review.
Select **Confirm** to close the reviewed selection. Select **Cancel** or press
**Esc** to keep the selection and return to the previous view.
See [close configuration](configuration.md#workspace-behavior) for the limits of **Automatic**.

## Navigation

To return to the previous pane or move forward, use **Cmd+Option+[** or **Cmd+Option+]** on macOS. Use **Alt+U** or **Alt+I** on Linux. Focus history includes panes on other connected hosts.

Select **Tab overview** to see the tabs on the current host. If you selected a session, only its tabs appear. Each open tab shows only its last focused pane, even in a wide window. Other tabs show **On host** and the working directory when available. Use the arrow keys or Tab to select a preview. Press **Enter** or click a preview to open the tab at its last focused pane. Press **Esc** to cancel. Browsing previews does not change the active tab or resize the terminals.

Press and hold a preview or press **Space** to select a tab. Checkboxes appear
while tabs are selected. Click another preview to change its selection. Mark each tab to close, then select **Close selected tabs** or press
**Delete**. The close uses one Undo entry for the group.

Press **Cmd+Shift+P** on macOS or **Alt+P** on Linux to search for
commands, tabs, panes, sessions, and saved hosts. Exact command names come
first, followed by names that start with the text you typed. For example,
type `ne` and press **Enter** to open a new tab.

In the command palette and pickers, type words in any order. Each word must
match part of a name, keyword, or other searchable field. For example,
`previous move tab` finds **Move tab to previous session**. In the tab picker,
`raven green` finds **Green Raven**. Use `quick look` for file previews or
`tunnel` for port forwarding.

Use **Ctrl+J** or **Ctrl+K** to move down or up one row. Use **Page Down** or
**Page Up** to move one page.

## Diagnostics

Open the command palette and select **Open diagnostics**. The diagnostics window
follows the workspace that opened it, even if you switch hosts in the main window.

- **Summary** shows the current connection, workspace sync and graphics status.
  It includes the number of tabs with pending edits and the focused terminal status.
- **Requests** shows up to 64 completed operations from all clients on the current host run.
  Each row shows the completion time in UTC, the operation name, and its result.
  Select **Failures only** to find failed operations. Select **Refresh** to
  read the latest log. A disconnect clears the list.
- **Network** shows the last 64 connection changes since Kade started following
  the workspace. It records connection attempts, disconnects, reconnects, host
  restarts, and changes to the selected remote path.

Select **Copy redacted report** to copy status and counts for a
[problem report](../how-to/report-a-problem.md). Use **Copy requests** or
**Copy network history** to include the rows you see. These copies contain
timestamps and safe labels. The requests and network pages do not show command
arguments, terminal contents, connection addresses, or host names. The summary
copy also omits device and driver details.

## Copy, search, and paste

Drag to select terminal text. If a program tracks the mouse, hold **Shift** to select text or scroll locally. Press **Ctrl+Shift+C** or **Cmd+C** to copy. To copy on mouse release, [enable `workspace.copy_on_select`](configuration.md#workspace-behavior).

Press **Ctrl+Shift+A** to select all available text. When you reconnect, the current screen can appear before the older lines. If you copy the full selection, Kade waits for those lines. The copy ends at the line you selected. A change of pane, screen, or selection cancels the pending copy. Search also waits for the older lines.

Press **Ctrl+Shift+F** or **Cmd+F** to search the text in the current pane. Press **Enter** for an older match or **Shift+Enter** for a newer match. The arrow buttons in the search bar do the same. Press **Esc** to close the search bar.

To enter Copy Mode, press **Cmd+Shift+C** on macOS or **Alt+Y** on Linux. Use the arrow keys to move through terminal text. Use **W**, **B**, and **E** to move to the next word, the previous word, or the end of a word. Hold **Shift** with these three keys to use whitespace as the only separator. Use **Page Up** and **Page Down** to scroll. Press **G** to go to the top, or **Shift+G** to go to the bottom. Press **V** to select characters, **Shift+V** to select lines, or **Ctrl+V** to select a block. Press **Y** to copy or **Esc** to exit. Kade restores the original scroll position when you leave Copy Mode.

In Copy Mode, press **/** to search toward newer output or **?** to search toward older output. Enter a term and press **Enter** to move to the match. Press **N** to repeat the search, or **Shift+N** to reverse its direction.

To [upload files over Iroh](remote-access.md#insert-a-file), drop up to eight files on a terminal or paste them with **Ctrl+Shift+V** or **Cmd+V**. Check the host and file names. Press **Ctrl+Enter** to upload. If you paste a clipboard image, the upload starts immediately.

The notice shows the current file and its progress. Press **Esc** or select **Cancel copy** to stop. Completed files stay on the host. After the full upload, Kade inserts the quoted paths before any keys you typed while you waited. Canceling an upload also discards these keys. If a dialog has focus, Kade copies the paths to the clipboard.

## Move and zoom panes

Open the pane sidebar in Focus Mode. Drag the handle from one pane row to another to swap their positions. The split sizes and running shells stay in place when you swap them.

Choose **Zoom pane** to give the focused terminal the full tab area. Choose **Restore split layout** to restore the splits. For either action, press **Cmd+Shift+Return** on macOS or **Alt+F** on Linux. All clients that show this tab see the same zoom.

Use **Move pane to tab** to send the focused pane to another tab in the same session. To move the shell to another session, move the whole tab. Kade opens the destination with the same shell. If the source becomes empty, it closes on all connected devices.

Use `kade-desktop --local --iroh WORK_KEY --iroh SERVER_KEY` to open three hosts in one window. Select a host in the sidebar or use **Next host** and **Previous host**. The tab picker also lists hosted tabs on other connected hosts. Select a result to switch to its host and tab. **Disconnect host** detaches the selected host and keeps its shells running.

## Window and sidebar

On Wayland, Kade requests client-side decorations when it opens a window. The window controls and drag area are in the sidebar when it is open and in the toolbar when the window is narrow.

In a wide window, use the sidebar button near the top-left corner to show or hide the sidebar. The button stays in the same place and the tiled panes fill the window when the sidebar is hidden. To hide the pane headers when you close the sidebar, set `pane_headers_when_sidebar_hidden = false` in the Lua configuration. Move the pointer along the top-left edge to reveal the button in the same place. You can also swipe horizontally on the trackpad. The shortcut is **Cmd+/** on macOS and **Alt+S** on Linux.

In Focus Mode, the active terminal fills the content area. Swipe horizontally on the trackpad or use the sidebar shortcut to show or hide the pane sidebar. Click a pane to focus it and close the list. Use **Up** or **Down** to change panes with the keyboard. Press **Enter** or **Esc** to close the list. The terminal does not receive typed or pasted text while the list is open. Find and Copy Mode close the list. If you open the list again, Kade leaves Copy Mode.

Move the pointer to the top-right corner to show the sidebar and exit controls. Choose **Toggle Focus Mode** to return to the workspace layout. On Linux, you can also press **Alt+Z**.

## Lua configuration

The default theme uses neutral grays on all platforms. Use [`config.lua`](configuration.md) to change the [theme, cursor, and font](themes.md). You can also set terminal padding, sidebar width, and the opacity of unfocused panes. The file can define shortcuts, shortcut modes, and [named actions with arguments](cli.md#run-a-named-action). Kade reloads the file when you save it.

Run [`kade-desktop config check`](configuration.md#check-the-configuration) to check the file without opening a window. Use `kade-desktop config show` for settings and `kade keymap` for shortcuts. Both commands print JSON based on the file and startup defaults. Changes in a running window do not appear in the output.
