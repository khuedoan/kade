# Desktop actions

Run `kade actions` to list the built-in actions. Each entry gives the stable action ID,
the palette label, and whether a trusted host can request the action with
[desktop control](desktop-control.md). The desktop also checks the current window.

Use the invocation in a [shortcut](default-keymaps.md) or a [Lua action](../how-to/create-action.md).
For example, `pane.split right` splits the active pane. To run it from a trusted host,
use `kade client do pane.split right --client laptop`.

Some actions take an argument.

- Use `window.select 3` to select the third tab or `pane.move_to_window 3` to move
  the focused pane there. Positions run from 1 through 9.
- Use `window.select WINDOW_ID` or `session.select SESSION_ID` for a stable target.
  Use a full ID from `kade window list` or `kade session list` on the active host.
- Use `block.close BLOCK_ID` to close a block in the current tab. Only a local action can close it.
- Use `pane.resize left 60` to move the divider on the left of the focused pane.
  The side that contains the focused pane gets 60 percent of the split. Use `left`,
  `right`, `up` or `down` with a whole percentage from 1 through 99.
  Kade also applies the minimum size of each pane.
- See [Terminal input](terminal-input.md) for scroll distances.

| Invocation | Label | Client |
| --- | --- | --- |
| `activity.group_by_priority` | Activity by priority | No |
| `activity.group_by_session` | Activity by session | No |
| `activity.show` | Activity | No |
| `app.check_for_updates` | Check for updates | No |
| `app.fullscreen` | Fullscreen | No |
| `app.new_window` | New window | No |
| `app.quit` | Quit | No |
| `block.close` | Close pane | No |
| `block.close BLOCK_ID` | Close block in current tab | No |
| `block.copy_id` | Copy block ID | No |
| `block.rename` | Rename pane | No |
| `config.open` | Open configuration | No |
| `config.reload` | Reload configuration | No |
| `diagnostics.open` | Open diagnostics | No |
| `directory.copy_path` | Copy host directory path | No |
| `directory.open` | Go to directory | No |
| `file.download` | Download file | No |
| `file.preview` | Preview file | No |
| `file.preview_visible` | Preview visible file | No |
| `file.quick_preview` | Quick preview | No |
| `font.decrease` | Decrease terminal font size | No |
| `font.increase` | Increase terminal font size | No |
| `font.reset` | Reset terminal font size | No |
| `help.getting_started` | Getting started | No |
| `history.back` | Navigate back | No |
| `history.forward` | Navigate forward | No |
| `host.add` | Add a machine | No |
| `host.disconnect` | Disconnect host | No |
| `host.forget` | Forget saved host | No |
| `host.forward` | Forward TCP port or socket | No |
| `host.manage` | Manage machines | No |
| `host.next` | Next host | No |
| `host.open_service` | Open a service in the browser | No |
| `host.previous` | Previous host | No |
| `host.save_to_home` | Save machine to home | No |
| `host.set_home` | Use current host as home | No |
| `palette.open` | Open command palette | Yes |
| `pane.balance` | Balance splits | Yes |
| `pane.close_others` | Close other panes | No |
| `pane.find` | Find pane | Yes |
| `pane.focus down` | Focus below | Yes |
| `pane.focus left` | Focus left | Yes |
| `pane.focus right` | Focus right | Yes |
| `pane.focus up` | Focus above | Yes |
| `pane.minimize` | Minimize floating pane | Yes |
| `pane.minimize_all` | Minimize all floating panes | No |
| `pane.move down` | Move down | Yes |
| `pane.move left` | Move left | Yes |
| `pane.move right` | Move right | Yes |
| `pane.move up` | Move up | Yes |
| `pane.move_to_window N` | Move pane to tab by position | Yes |
| `pane.new_window` | Move pane to new tab | No |
| `pane.next` | Next pane | Yes |
| `pane.next_window` | Move pane to next tab | No |
| `pane.pick_window` | Move pane to tab | No |
| `pane.prefer_side_by_side` | Prefer side-by-side splits | Yes |
| `pane.prefer_stacked` | Prefer stacked splits | Yes |
| `pane.previous` | Previous pane | Yes |
| `pane.previous_window` | Move pane to previous tab | No |
| `pane.resize EDGE PERCENT` | Resize focused side of a split | Yes |
| `pane.resize grow` | Grow split | Yes |
| `pane.resize shrink` | Shrink split | Yes |
| `pane.restore` | Restore floating pane | Yes |
| `pane.split best` | Split pane best fit | Yes |
| `pane.split down` | Split pane down | Yes |
| `pane.split left` | Split pane left | Yes |
| `pane.split right` | Split pane right | Yes |
| `pane.split up` | Split pane up | Yes |
| `pane.toggle_float` | Float or dock pane | Yes |
| `pane.toggle_zoom` | Zoom or restore pane | Yes |
| `project.agents` | Project agents | No |
| `session.close` | Close session | No |
| `session.find` | Switch session | Yes |
| `session.move_down` | Move session down | No |
| `session.move_up` | Move session up | No |
| `session.new` | New session | No |
| `session.next` | Next session | No |
| `session.previous` | Previous session | No |
| `session.remove` | Remove empty session | No |
| `session.rename` | Rename session | No |
| `session.select SESSION_ID` | Select session | Yes |
| `settings.open` | Settings | No |
| `sidebar.filter` | Filter sidebar | No |
| `sidebar.toggle` | Toggle sidebar | Yes |
| `sidebar.toggle_activity` | Toggle Activity sidebar | No |
| `sidebar.toggle_focus_mode` | Toggle Focus Mode | Yes |
| `terminal.bottom` | Scroll to bottom | Yes |
| `terminal.copy` | Copy terminal selection | No |
| `terminal.copy_mode` | Enter copy mode | No |
| `terminal.find` | Find terminal text | Yes |
| `terminal.insert_file` | Insert file | No |
| `terminal.insert_folder` | Insert folder | No |
| `terminal.insert_path` | Insert host path | No |
| `terminal.new` | New terminal | Yes |
| `terminal.new_float` | New floating terminal | No |
| `terminal.next_prompt` | Next prompt | Yes |
| `terminal.paste` | Paste into terminal | No |
| `terminal.previous_prompt` | Previous prompt | Yes |
| `terminal.recent_paths` | Recent host paths | No |
| `terminal.reconnect` | Retry terminal connection | No |
| `terminal.release_control` | Release pane control | No |
| `terminal.request_control` | Request pane control | No |
| `terminal.scroll -0.5 pages` | Scroll up half a page | Yes |
| `terminal.scroll -1 lines` | Scroll up one line | Yes |
| `terminal.scroll 0.5 pages` | Scroll down half a page | Yes |
| `terminal.scroll 1 lines` | Scroll down one line | Yes |
| `terminal.scroll AMOUNT UNIT` | Scroll by lines or pages | Yes |
| `terminal.select_all` | Select all scrollback | No |
| `terminal.take_control` | Take pane control | No |
| `terminal.toggle_quick` | Toggle quick terminal | No |
| `terminal.top` | Scroll to top | Yes |
| `window.close` | Close tab | No |
| `window.close_left` | Close tabs to the left | No |
| `window.close_others` | Close other tabs | No |
| `window.close_right` | Close tabs to the right | No |
| `window.detach` | Open tab in new window | No |
| `window.find` | Switch tab | Yes |
| `window.last` | Last tab | No |
| `window.mark_read` | Mark tab read | No |
| `window.mark_unread` | Mark tab unread | No |
| `window.move_left` | Move tab earlier | Yes |
| `window.move_right` | Move tab later | Yes |
| `window.move_to_session` | Move tab to session | No |
| `window.mute` | Mute tab | No |
| `window.new` | New tab | Yes |
| `window.next` | Next tab | Yes |
| `window.next_session` | Move tab to next session | No |
| `window.overview` | Tab overview | Yes |
| `window.previous` | Previous tab | Yes |
| `window.previous_session` | Move tab to previous session | No |
| `window.remove` | Remove empty tab | No |
| `window.rename` | Rename tab | No |
| `window.select N` | Select tab by position | Yes |
| `window.select WINDOW_ID` | Select tab | Yes |
| `window.unmute` | Unmute tab | No |
| `workspace.undo` | Undo close | No |
| `worktree.select` | Pick worktree | No |
