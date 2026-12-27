# Change a shortcut

## Record a desktop shortcut

1. Choose **Settings** in the command palette.
2. Select **Shortcuts**, or use **Search settings** to find the action.
3. Under **Record by**, keep **Key name** to follow the keyboard layout. Select **Position** to use the same physical key when you change layouts.
4. Select the current shortcut or **Record**. Press the new key combination. Press **Esc** to cancel.
5. Select **Save**. If another action uses the shortcut, choose a different combination.

To restore the shortcut from Lua or the Kade defaults, select **Reset**, then
select **Save**.

## Set a key sequence in Lua

To open a tab with **Ctrl+B** followed by **T**, set a sequence in Lua.

Add the following binding to your [configuration file](../reference/configuration.md).
If you already have a `shortcuts.bindings` table, you only need the line with `ctrl+b > t`.

```lua
return {
    shortcuts = {
        bindings = {
            ["ctrl+b > t"] = "window.new",
        },
    },
}
```

Save the file and try the shortcut.
You have 1.5 seconds to press **T** after **Ctrl+B**.

For another command, use its [action ID](../reference/actions.md) from `kade actions`.

## Troubleshooting

If the shortcut doesn't work, check the file and list the bindings.

```sh
kade-desktop config check
kade keymap
kade actions
```

Kade keeps the last valid settings if there's an error.
See [shortcut modes](shortcut-mode.md) if you want the same key to do different things.
