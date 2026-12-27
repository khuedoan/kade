# Workspace events

Use [`kade events`](cli.md#stream-workspace-events) to read the event stream
from a terminal. In a [host script](lua.md), use `kade.subscribe()` or
`kade.on(kind, callback)`.

Every event has a `kind`. Terminal events also carry `pane` and `process`.
If the terminal belongs to a named session, the event carries its `session` ID.
Compare the process with `pane:matches(event.process)` before you act on an event.

## Terminal events

| Kind | Additional fields |
| --- | --- |
| `pane_created`, `pane_closed`, `pane_restored` | None |
| `pane_transferred` | `previous_session`, or null if the pane came from the ungrouped workspace |
| `pane_focused` | `attachment` |
| `owner_changed` | `controller` |
| `pane_resized` | `rows`, `cols` |
| `bell` | None |
| `title_changed` | `title`, up to 2048 UTF-8 bytes |
| `pwd_changed` | `pwd`, up to 2048 UTF-8 bytes |
| `child_exit` | `code` |
| `progress_changed` | `progress` |
| `ports_changed` | `ports`, with a [port subscription](cli.md#find-a-development-server) |

A focus request can leave the controller unchanged. A child can exit before its pane closes.
Use [job status](host-lua.md) to check a result after a disconnect.

## Session and client events

| Kind | Fields in addition to `kind` |
| --- | --- |
| `session_created`, `session_renamed`, `session_deleted`, `session_closed`, `session_restored` | `session`, `name` |
| `client_connected`, `client_disconnected` | `client`, `registration` |
| `click`, `selection`, `clipboard_copy`, `clipboard_paste` | `client`, `registration`, `pane`, `process` |

The host assigns a new `registration` ID each time a desktop connects. The ID stays the same for its interaction events and its disconnect. Use it to distinguish two connections that reuse a `client` name. The ID does not grant access to the desktop or its Undo history.

The last row requires [interaction reporting](desktop-control.md#report-desktop-interactions).
It omits clipboard data and selected text.

## Provider events

An [installed executable provider](api.md#executable-providers) can emit a
declared event after a successful method call. A `provider_event` has the
service block ID in `block`, the installed provider name in `provider`, the
declared event name in `name`, and the declared fields in `payload`. If the
block belongs to a named session, the record has its `session` ID.

Use `kade events -s SESSION`, `kade events --all`, or `kade.subscribe()` on
the local host. The host delivers provider events only to local subscribers.

## Stream limits

Subscribe before the operation you want to observe. The server can drop a slow subscriber
when its 128-event queue fills. After a disconnect, subscribe again and read the current state.
For layout changes use `kade.events()`, which yields full snapshots.
