# Configure your first terminal

You will change the font size and add a shortcut that opens a tab.

## Find the file

Choose **Open configuration** in the command palette.
If you have no file yet, create `config.lua` in the [configuration directory](../reference/configuration.md#file-locations).
The default path on Linux and macOS is `~/.config/kade/config.lua`.

## Change the font and add a shortcut

For a new file, use this example. If you have settings already, add the fields to the existing tables.
Keep one `return` statement at the end of the file.

```lua
return {
    terminal = {
        font_size = 16,
    },
    shortcuts = {
        bindings = {
            ["ctrl+b > t"] = "window.new",
        },
    },
}
```

Save the file. In a shell with the Kade programs on your path, run these commands.

```sh
kade-desktop config check
kade keymap
```

The first command checks the file. The second lists `ctrl+b>t` with the action `window.new`.

## Try the change

1. Open a new Kade window to see the configured font size.
2. Press **Ctrl+B** and release both keys.
3. Within 1.5 seconds, press **T**. A new tab opens.

Remove the binding and save to restore the previous behavior.
See [key sequences](../how-to/configure.md) and [shortcut modes](../how-to/shortcut-mode.md) for more options.
