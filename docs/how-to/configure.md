# Change a shortcut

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
