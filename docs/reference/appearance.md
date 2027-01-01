# Set the pane, sidebar, and terminal appearance

Set these preferences in the desktop configuration. Save the file to apply them to the open host views. [Desktop configuration](configuration.md)

```lua
return {
    workspace = {
        pane_focus_highlight = true,
        tab_icons = false,
        tab_indicators = true,
    },
    theme = {
        dark = {
            focus = "#8abaff",
            sidebar_text = "#d8d8dc",
            sidebar_title = "#f2f2f4",
            sidebar_muted = "#9b9ba3",
        },
    },
    terminal = {
        font_family = "Fira Code",
        font_bold_family = "Fira Code",
        font_italic_family = "JetBrains Mono",
        font_bold_italic_family = "JetBrains Mono",
        font_fallbacks = { "Noto Sans Mono", "Noto Color Emoji" },
        ligatures = true,
        cursor_blink = true,
    },
}
```

## Pane and tab preferences

| Field in `workspace` | Effect |
| --- | --- |
| `pane_focus_highlight` | Set to `true` to show an outline on the focused pane when several panes are visible. This includes compact layouts. Set to `false` to hide the focus outline. Omit the field to use the layout defaults. |
| `tab_icons` | Show a program icon for one pane. For split tabs, show the layout and highlight the focused pane. Set to `false` to hide both. The default is `true`. |
| `tab_indicators` | Show activity and unread dots. A collapsed session shows the most urgent activity of its unmuted tabs, or an unread dot. Set to `false` to hide these indicators. The default is `true`. |

The focus outline uses `focus` from the current theme when you enable `pane_focus_highlight`. Set `sidebar_text` for host and session labels, `sidebar_title` for tab titles, and `sidebar_muted` for secondary labels such as paths. Use a color in the form `"#RRGGBB"` for each field. Set these fields in `theme.dark`, `theme.light`, or both. [Themes](themes.md)

## Terminal fonts and cursor

| Field in `terminal` | Effect |
| --- | --- |
| `font_family` | Set the main font family. |
| `font_bold_family`, `font_italic_family`, `font_bold_italic_family` | Set the font family for each text style. An omitted field uses the main family. |
| `font_fallbacks` | Give up to 32 font families in the order to try for missing glyphs. |
| `ligatures` | Set to `true` to enable common and contextual OpenType ligatures in supported fonts. Set to `false` to disable them. Omit the field to use the font and platform defaults. |
| `cursor_blink` | Set the initial blink state for the active pane. The default is `false`. Terminal programs can change this state. |

Use installed fonts. If a font lacks a prompt symbol, Kade tries the bundled symbol font. For text styles, choose a family with the applicable bold or italic face. Ligatures can join adjacent characters with the same terminal style. The selected font determines which characters can join.
