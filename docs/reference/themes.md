# Set the theme, cursor, and terminal font

Set `theme.mode` in [config.lua](configuration.md) to `"dark"`, `"light"`, or `"system"`. The default dark theme uses neutral grays on all platforms. The system mode follows changes to the operating system appearance. Save the file to update all host views on this desktop.

## Define colors in Lua

This example uses one accent color for the desktop, cursor, and blue terminal text in each mode. Add the tables to your existing configuration if you already have a `return` statement.

```lua
local function scheme(background, foreground, accent)
    return {
        canvas = background,
        text = foreground,
        accent = accent,
        background = background,
        foreground = foreground,
        cursor = accent,
        palette = { [4] = accent, [12] = accent },
    }
end

return {
    theme = {
        mode = "system",
        dark = scheme("#20242b", "#dadfe6", "#8abaff"),
        light = scheme("#fffdf8", "#302c29", "#1058a3"),
    },
    terminal = {
        cursor_style = "bar",
        font_size = 16,
    },
}
```

Each color is a string in the form `"#RRGGBB"`. Set only the colors you want to change. Kade uses the defaults for that mode for all other colors. The desktop and terminal can use different colors.

| Field in `theme.dark` or `theme.light` | Use |
| --- | --- |
| `canvas`, `chrome`, `surface` | Workspace background, sidebar and toolbars, and raised controls |
| `text`, `title`, `muted` | Desktop text, headings, and secondary labels |
| `selection`, `edge`, `focus` | Selected rows, dividers, and the focused pane border |
| `accent`, `success`, `warning`, `error` | Active controls and status indicators |
| `overlay` | Shade behind dialogs |
| `foreground`, `background` | Terminal text and background |
| `cursor` | Terminal cursor |
| `selection_foreground`, `selection_background` | Selected terminal text and its background |
| `palette` | Terminal colors by index from 0 to 255 |
| `force_palette_for_text` | Match program text to the active theme palette. The default is `false`. |
| `auto_contrast` | Set to `true` to adjust low-contrast terminal text toward black or white. The default is `false`. |

When a program requests faint text (SGR 2), Kade mixes two parts of the text color with one part of the cell background. SGR 22 restores normal intensity. Selected text keeps the selection colors.

Automatic contrast applies after this mix. It uses the [4.5 to 1 contrast ratio for normal text](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html). It leaves concealed text hidden.

Use numeric keys in `palette`. Index 0 is black. Indices 1 through 7 are red, green, yellow, blue, magenta, cyan, and white. Indices 8 through 15 are their bright variants. Indices 16 through 255 use the xterm defaults unless you override them. Programs can still set explicit RGB colors.

## Force theme palette for text

Set `force_palette_for_text` for each theme that should use it. Both themes
default to `false`. To match text only in dark mode, use this configuration.

```lua
return {
    theme = {
        mode = "system",
        dark = {
            force_palette_for_text = true,
            palette = { [4] = "#729cfa", [180] = "#e62169" },
        },
        light = { force_palette_for_text = false },
    },
}
```

Kade resolves RGB and indexed text colors, then selects the closest color
from entries 0 through 15 and any other indices you set. It compares the
sum of the squared differences in the red, green and blue channels.
A tie uses the lower index. A match cannot turn visible text into its
background color. If no entry is usable, Kade keeps the program color.

With inverse video, Kade swaps the colors first. It matches the visible
text, then applies faint intensity and automatic contrast. Default text,
backgrounds, images, cursor colors and selection colors keep their usual
rules. Hidden text stays hidden.

Save the file to update visible text and scrollback on this desktop.
Set the option to `false` to restore the original colors. The shell and
the remote program keep running.

## Set the cursor

Set `terminal.cursor_style` to `"bar"`, `"underline"`, or `"block"`. The default is a bar on all platforms.

An application can change the cursor shape, set the blink state, or hide the cursor. For example, Neovim can use a block in normal mode, a bar in insert mode, and an underline in replace mode. A block keeps the character visible. On a wide character, a block or underline spans both cells. An inactive pane shows an outline when the application leaves the cursor visible.

Use `terminal.cursor_effect` to add an optional decoration. [Cursor effects](appearance.md#cursor-effects)

## Change the terminal font size

Use these shortcuts or select a command in the [command palette](default-keymaps.md). You can also use the command names in Lua shortcut bindings.

| Command | Linux | macOS |
| --- | --- | --- |
| Increase terminal font size | Ctrl+= | Cmd+= |
| Decrease terminal font size | Ctrl+- | Cmd+- |
| Reset terminal font size | Ctrl+0 | Cmd+0 |

Each step changes the size by one, from 8 to 40. Kade scales the cells with the text, including any custom cell dimensions. These commands affect all panes on the active host in this app. They do not edit your file. Reset, a successful configuration reload, or a restart restores the configured size.

## Sample color schemes

The [sample configuration](../assets/config.lua) defines nine color schemes.
To switch between the two One palettes, change `theme = one_dark` to `theme = one_light` and save the file.

| Palette | Light | Dark |
| --- | --- | --- |
| One | [One Light](../assets/one-light.lua) | [One Dark](../assets/one-dark.lua) |
| Tomorrow | [Tomorrow](../assets/tomorrow.lua) | [Tomorrow Night](../assets/tomorrow-night.lua) |
| Gruvbox | [Gruvbox Light](../assets/gruvbox-light.lua) | [Gruvbox Dark](../assets/gruvbox-dark.lua) |
| Solarized | [Solarized Light](../assets/solarized-light.lua) | [Solarized Dark](../assets/solarized-dark.lua) |
| Dracula | | [Dracula](../assets/dracula.lua) |

The sample also changes keyboard shortcuts. To keep your own shortcuts, copy only the color tables and the `theme` setting.
