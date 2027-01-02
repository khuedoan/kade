# GPUI Linux backend

The [pinned GPUI workspace](build.md#physical-shortcut-events) handles missing keymaps and modifier events before the first keymap. Kade keeps these Wayland changes.

- Report pointer movement when an external file drag enters a window. Otherwise GPUI can suppress the drop target after keyboard input.
- Clear the XKB Compose sequence when the input handler loses its marked text. A pane can close while the Wayland window keeps keyboard focus.
- Read copied files as paths when the clipboard offers both a file list and text. Fall back to text if the file list is invalid.

Kade also uses three backend extensions.

- Wayland attaches the evdev code and original modifiers to each press and repeat. See [physical shortcut events](build.md#physical-shortcut-events).
- The XKB translation maps media keys to GPUI names. It distinguishes Play from the combined Play/Pause key.
- `show_system_notification` can request a theme sound, suppress sound or keep the desktop service's default policy through XDG notification hints.

The optional `presentation-trace` feature reports renderer submission times and Wayland presentation feedback. Only the Linux desktop benchmark enables this feature.

Before you remove the Cargo patch, run `just test-desktop` on Linux with the new release. The tests `late_keyboard`, `desktop_composition_ends_with_the_original_pane`, `desktop_file_drop`, and `desktop_client_control` cover these changes.
