# Default keymaps

Use **Cmd** on macOS and **Alt** on Linux for **Mod**.

| Action | Shortcut |
| --- | --- |
| Focus left, down, up, or right | Mod+H, J, K, or L |
| Exchange the focused pane with its neighbor | Mod+Shift+H, J, K, or L |
| Select the previous or next tab | Mod+[ or Mod+] |
| Move a pane to the previous or next tab | Mod+Shift+[ or Mod+Shift+] |
| Select a tab by position | Mod+1 through Mod+9 |
| Split to fit, create a tab, or close a pane | Mod+Enter, Mod+T, or Mod+W |
| Copy or paste | Mod+C or Mod+V |
| Open the command palette | Mod+Shift+; |
| Open settings | Mod+, |
| Quit Kade | Mod+Q |

Use `kade keymap` to check unassigned keys on your platform.
The operating system can reserve combinations such as **Cmd+Tab** and **Cmd+Space**.

## Key sequences

Press and release **Mod+;** to start a key sequence. Press the keys in order. Press **Escape** to cancel.

For example, to toggle full screen, release **Mod+;**, press **W**, then press **F**.
Use [key sequences](../how-to/configure.md) for a single command or a
[shortcut mode](../how-to/shortcut-mode.md) for repeated commands.

| Keys after Mod+; | Action |
| --- | --- |
| **a**, **m**, **1** through **9** | Show activity, choose a destination tab, or move the pane to a numbered tab |
| **:** or **?** | Open the command palette or the getting started guide |
| **p p** or **p n** | Select a project session or create a session |
| **p w** or **p a** | Pick a Git worktree or show project agents |
| **w s** or **w v** | Split below or to the right |
| **w f** or **w =** | Toggle full screen or balance the splits |
| **w r** | Enter resize mode. Use **h** or **-** to shrink and **l** or **=** to grow. Press **Escape** to exit. |
| **Tab Tab** or **Tab n** | Return to the last tab or create a tab |
| **Tab [** or **Tab ]** | Move the tab backward or forward |
| **o t** or **o f** | Open a hosted tab in another window or preview a file |
| **t f** or **t b** | Float or dock a pane, or toggle the sidebar |
| **s c** or **s r** | Open the configuration or reload it |

The sequence **Mod+;**, **Space** has no default action.

## Mac shortcuts

The default shortcuts leave **Option** with letters, digits and punctuation
available for [terminal input](mac-settings.md#use-the-option-key-in-a-terminal).
Use **Cmd+Shift+P** to find commands such as **Switch tab**, **Tab overview**,
**Toggle Focus Mode**, **Prefer side-by-side splits** and **Prefer stacked splits**.

| Mac action | Shortcut |
| --- | --- |
| Open the command palette | Cmd+Shift+P |
| Switch host or session | Cmd+; then P P |
| Find a pane | Cmd+P |
| Show or hide the sidebar | Cmd+/ |
| Show activity | Cmd+. |
| New session | Cmd+N |
| New window | Shift+Cmd+N |
| New tab in the current folder | Cmd+T |
| Choose a folder | Cmd+Shift+G |
| Next or previous tab | Ctrl+Tab or Ctrl+Shift+Tab |
| Select a tab by position | Cmd+1 through Cmd+9 |
| Go back or forward in the focus history | Cmd+Option+[ or Cmd+Option+] |
| Split the focused pane to fit its size | Cmd+Return or Option+Return |
| Split right or down | Cmd+D or Cmd+Shift+D |
| Focus an adjacent pane | Cmd+Option+arrow key |
| Cycle panes | Option+Tab |
| Enter resize mode | Cmd+; then W R |
| Zoom or restore a pane | Cmd+Shift+Return |
| Float or dock a pane | Cmd+Option+Return |
| Jump to the previous or next shell prompt | Option+Up or Option+Down |
| Search the terminal | Cmd+F |
| Enter copy mode | Cmd+Shift+C |
| Select all scrollback | Cmd+A |
| Preview a file | Cmd+Y |
| Close a pane or a tab | Cmd+W or Cmd+Option+W |
| Undo close | Cmd+Shift+T |

## Linux shortcuts

| In the app | Shortcut |
| --- | --- |
| Find a workspace command | Alt+p, type to filter, ↑/↓ to choose, Enter to run, Esc to dismiss |
| Find a pane | Alt+o lists the current tab. Type to search across tabs and hosts. Press Enter to focus the selected pane. |
| Switch tab | Alt+Shift+W or click the tab name |
| [Switch session](desktop.md#tabs-and-sessions) | Alt+m |
| [Preview the file under the pointer](file-preview.md) | Alt+Shift+Q |
| Preview open tabs | Alt+g or **Tab overview** in the command palette |
| New tab | Alt+t or **+** in the tab picker |
| Step to the previous or next tab | Alt+[ or Alt+] |
| Go to a tab by position | Alt+1 through Alt+9 |
| Split the focused pane to fit its size | Alt+Enter |
| Toggle the sidebar | Alt+s or horizontal trackpad swipe in a wide window |
| Toggle Focus Mode | Alt+z or **Toggle Focus Mode** in the command palette |
| Choose the split direction for **New terminal** | Alt+B (side by side) or **Prefer stacked splits** in the command palette |
| Focus the neighboring pane | Alt+h/j/k/l |
| Jump to the previous or next shell prompt | Alt+Up / Alt+Down |
| Cycle panes, including in a narrow window | Alt+N |
| Zoom or restore the focused pane | Alt+f |
| Resize the focused split | Alt+= / Alt+- |
| Select all scrollback | Ctrl+Shift+A |
| Paste into the terminal | Ctrl+Shift+V |
