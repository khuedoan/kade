# Resize a split with a shortcut mode

A [sequence](configure.md) runs one command. A mode changes what the next keys do until you leave it.

## Use the built-in resize mode

1. Open two panes in a tab. Focus the pane you want to resize.
2. Press **Mod+;**, release the keys, then press **W** and **R** in order.
   Use **Cmd** on macOS and **Alt** on Linux for **Mod**.
3. Press **H** to shrink the pane or **L** to grow it. Repeat as needed.
4. Press **Esc** to return to terminal input.

## Change the keys

Add these tables to [config.lua](../reference/configuration.md).
This example gives **Ctrl+B**, **R** its own mode.

```lua
return {
    shortcuts = {
        bindings = {
            ["ctrl+b > r"] = "mode.enter size",
        },
        modes = {
            size = {
                bindings = {
                    left = "pane.resize shrink",
                    right = "pane.resize grow",
                    enter = "mode.exit",
                },
            },
        },
    },
}
```

Run `kade keymap` and find `size` under `modes`.
Enter the mode, press an arrow key twice, then press **Enter**.

Set `once = true` beside `bindings` to leave after one command.
Set `exclusive = false` to pass unbound keys to earlier modes and normal shortcuts.
A binding of `false` in a mode consumes that key.

If **Esc** cancels an incomplete sequence, press it again to leave the mode.
Use `mode.exit_all` to leave nested modes in one step.
