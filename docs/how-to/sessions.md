# Group tabs by project

If you have several projects on the same host, you can give each one its own session.
This keeps the tabs for your website out of the way when you work on your blog.

## Create a session

1. On the host where you want to work, press **Cmd+Shift+P** on macOS or **Alt+P** on Linux.
2. Select **New session**.
3. Enter the project name and press **Enter**. The new session opens with one tab.

## Open a folder on macOS

In Finder, select one folder and open its **Services** menu. Choose
**New Kade Tab at Folder** or **New Kade Session at Folder**.
You can also drag one folder onto the Kade icon in the Dock to open a new tab.

Kade opens a terminal on this Mac in the selected folder. A new tab uses the
current local session if one is open. If a Finder service is missing, enable
it in **System Settings → Keyboard → Keyboard Shortcuts → Services**.

## Move existing tabs into the session

For one tab, right-click its name and select **Move to session**. Choose the project name.

For several tabs on the same host, follow these steps.

1. In the command palette, choose **Switch session**, then **All tabs**.
2. Choose **Tab overview** in the command palette.
3. Use the arrow keys to reach each tab. Press **Space** to select it.
4. Press **S** and choose the destination session.

## Switch projects

On macOS, press **Cmd+;**, then **P** twice. On Linux, press **Alt+M**. Type part of the host or session name. Select a session to limit the sidebar and tab picker to that project. Choose **All tabs** to clear the filter.

To go back or forward in the pane history, press **Cmd+Option+[** or **Cmd+Option+]** on macOS. On Linux, press **Alt+U** or **Alt+I**.
