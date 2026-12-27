# Your first workspace

Let's set up a tab for a project with two shells side by side.
We'll use one to run tests and keep the other free for commands.

[Open Kade](../reference/installation.md) if you haven't already.

Use these [default shortcuts](../reference/default-keymaps.md) for this guide.

| Action | macOS | Linux |
| --- | --- | --- |
| New tab | Cmd+T | Alt+T |
| Open the command palette | Cmd+Shift+P | Alt+P |
| Focus the pane on the left | Cmd+H | Alt+H |
| Zoom or restore a pane | Cmd+Shift+Return | Alt+F |

## Create a tab

Open a new tab.
Open the command palette and search for **Rename tab**.
Name the tab `Website` and press **Enter**.

You should now see **Website** in the sidebar.

## Split the terminal

In the command palette, select **Split pane right**.
You should see two shell prompts.

Click the right pane and run this command to simulate a test result.

```sh
echo "All tests passed"
```

Move the focus back to the left pane.
Run `echo "Ready to publish"` there.
You can still see the test result on the right.

## Switch between tabs

Open another tab.
Where did the test result go?

In the command palette, select **Switch tab**. Type `Website` and press **Enter**.
Both panes should be right where you left them.

Use the zoom shortcut to show one pane.
Press it again to see both panes.

If you work on several projects, you can [give each project its own session](../how-to/sessions.md).
