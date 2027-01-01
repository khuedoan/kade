# Find text and preview files

Suppose you want to find the **Deployment** tab in the [example workspace](../concepts/workspaces.md).
If you have the Kade source files, try this in the `docs` directory.

```sh
head -16 concepts/workspaces.md
```

You can search the output and then open the file to read the rest.

## Find and copy a line

1. Focus the terminal. Press **Cmd+F** on macOS or **Ctrl+Shift+F** on Linux.
2. Type the search term. Press **Enter** for an older match or **Shift+Enter** for a newer one.
3. Press **Esc** to close the search bar.
4. Drag across the text. Hold **Shift** if the program uses the mouse.
5. Press **Cmd+C** on macOS or **Ctrl+Shift+C** on Linux.

![Kade highlights Deployment in the terminal](../assets/find.png)

To work with the keyboard alone, press **Cmd+Shift+C** on macOS or **Alt+Y** on Linux. Move to the line with the arrow keys. Press **Shift+V** to select the line, then **Y** to copy it.

## Inspect a file in the output

1. Point at the file name and press **Alt+Shift+Q** on Linux or **Cmd+Y** on macOS. To choose from a list, select **Preview visible file** in the [command palette](../reference/default-keymaps.md). Press **Space** for a local preview or **Enter** for a shared split.
2. Press **Left** or **Right** to inspect other files in view.
3. Choose **Save a copy** to keep the displayed version under a new name.
4. Press **Esc** to return to the shell.

For this example, point at `concepts/workspaces.md` in the command and press **Alt+Shift+Q** on Linux or **Cmd+Y** on macOS.
The preview shows the full file, including the text after the first 16 lines.

![Kade displays the session tree and its description in the file preview](../assets/preview.png)

If the path is outside the visible output, choose **Preview file** and enter the absolute path. This opens a shared split. Check the [preview limits](../reference/file-preview.md#supported-files) if the file does not open.

## Upload files to a remote pane

Drop up to eight regular files on the pane. Check the destination host and names before you press **Ctrl+Enter**. Wait until Kade inserts the quoted paths before you type more text.

Press **Esc** to cancel. Completed files stay on the host. See [file transfer](../reference/remote-access.md#insert-a-file) for folder uploads and size limits.
