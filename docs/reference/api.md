# Workspace socket API

Kade exposes each local workspace through a private Unix domain socket on Linux and macOS. A local process with access to the socket can read and control its terminals. See [File locations](configuration.md#file-locations) for the socket path.

Each frame starts with a one-byte operation and a four-byte unsigned payload length in big-endian order. A frame carries up to 16,384 bytes.

Use one frame for a JSON message up to 16,384 bytes. For a longer message, send the same operation with an empty payload. Send the JSON in nonempty `i` frames and finish with an empty `x` frame. Each chunk except the last must fill a frame. The maximum message size is 2 MiB. This rule applies to commands, JSON reply records and catalog messages. A record terminator is separate from the final command status.

## JSON command-line API

`kade api request COMMAND_JSON` runs a workspace command through the local socket. `kade peer api request COMMAND_JSON` runs the same command through Iroh. Pass the host public key to `kade peer` on standard input. Both return one JSON object with `records`, `output` as an array of bytes, and `code`. Use a socket client for the long-running `client.subscribe`, `filesystem.watch`, and `server.events` streams.

Use `kade api methods` to list the operations and protocol version of the CLI build. Run `kade api schema` for the JSON Schema of all requests, or `kade api schema window.launch` for one operation. These commands work offline. The schema describes the JSON format. The host also checks resource limits, ownership and the current workspace state.

Both JSON CLI commands require an object with an `op` field. The CLI checks the object before it connects. An invalid request prints `bad_request` and exits with status 1. An unsupported `op` prints `method_not_found` and exits with status 3. The diagnostic can name a supported field or describe its rule. It omits raw keys and values from the request.

`api catalog` returns one catalog snapshot. `api watch` prints each new snapshot as a separate JSON line. The local socket or the Iroh publisher checks access for each connection.

```sh
kade api request '{"op":"terminal.resolve","name":"main"}'
kade peer api watch < host-key.txt
```

Use `kade peer shared REQUEST_JSON` with the public key of your home host. The `hosts` operation reads the shared host list.

Use `edit_hosts` with an `edits` array to change one or more entries. Use `{"edit":"save","id":"…","name":"Build box"}` to save an entry. For a private route, add the encoded address in `route`. If you omit `route`, the client uses public key discovery. The host rejects unknown entry fields and addresses for a different key. Use `{"edit":"forget","id":"…"}` to remove an entry. The host applies the edits together if the final list has at most 128 entries. A directory entry gives no access to a host.

## File layouts

Use `window.files` to save file panes in an existing window. Set `id` to the window ID. In `at`, use the host epoch and the window’s last file revision from `file_windows`. Use revision zero for the first edit. If another client changed the layout, read the catalog again before you retry.

The `content` object contains the window `id`, its `session`, a `layout` with block IDs, a `files` map from file block IDs to absolute host paths, and an optional `focused` file ID. The host assigns the revision. The total size of all file paths in the workspace cannot exceed 256 KiB. Omit `content` to remove all files from the window. The host keeps terminal processes in the ordinary window list. A window with only files stays in `file_windows` until its last file closes.

## Host compatibility

Protocol 28 is the current workspace protocol. The CLI can use all protocol 27 commands on a protocol 27 host. The CLI can use the operations below on a running protocol 23 or 26 host. The same rules apply through a local socket and through an authorized Iroh publisher.

| Resource | Operations on protocols 23 and 26 |
| --- | --- |
| Catalog | `api catalog`, `api watch`, and `window list` |
| Server | `server.info`, `server.logs`, `server.status`, and `server.wait` |
| Session | `session.inspect`, `session.list` for open sessions, `session.create` with no initial windows, `session.rename`, `session.delete` for an empty session, and `session.move` |
| Window | `window.inspect`, `window.launch`, `window.focus`, `window.rename`, `window.move`, `window.transfer`, `window.resize`, `window.layer`, and `window.arrange` |
| Block | `block.list`, `block.inspect`, `block.event`, `block.rename`, `block.focus`, and `block.zoom` |
| Terminal | `terminal.list`, `terminal.resolve`, `terminal.capture`, and `terminal.run` |

Most other workspace commands require protocol 27 or later. Examples include guarded close, Undo, `block.move`, `block.swap`, relative focus, and session creation with initial windows. Shared file panes, desktop workspace connections and the interactive `kade tty` command require protocol 28. Host updates, configuration reloads, and saved layout formats have separate version checks.

The host reports its own protocol in `server.info` and catalog snapshots. An older host returns its original records. For example, `session.create` on an older host returns the session ID and name.

To check the host on the connection that will carry a command, send a `?` frame with an unsigned two-byte protocol number in big-endian order. The host replies with a `?` frame. Its JSON object contains `protocol`, `epoch`, `host_name`, and `host_build`. Read `protocol` first. A host closes the stream if the probe uses a different protocol.

The CLI first probes for protocol 28. When the host reports protocol 23, 26, or 27 and the command supports it, the CLI opens a new stream to the same endpoint. The new stream must confirm that protocol and the original `epoch` before the CLI sends one command. The publisher checks the device's access on each stream.

Stop if discovery fails. A lost reply can mean that the host applied a command. Check the catalog before you send another command.

The host keeps the 128 most recent successful requests for each of `terminal.run` and `window.launch` for up to 60 seconds. Each receipt belongs to the local caller or to one authenticated remote device. A retry with the same `request_id` and launch arguments returns the original result, even if the terminal closed. A different launch with the same key fails. A restart clears these receipts. Never retry after the receipt can expire or the host changes.

The version and source fingerprint in `host_build` identify the host build. A host restart ends live processes and cancels Undo. See [session restore](session-restore.md) for what Kade can recover. Saved state from another format is rejected. Do not run two hosts on the same socket.

## Host diagnostics

Kade sends warnings and errors to standard error. Set `RUST_LOG` when you
start a process to change the level for that process. Use `RUST_LOG=off` to
disable the diagnostic stream. Errors returned to the caller and interactive
prompts still appear.

```sh
RUST_LOG=kade_server=debug kade host
RUST_LOG=kade_client=debug kade api request '{"op":"server.info"}'
```

The trace can include host run, request, session and block IDs, revision
numbers, timings and error codes. Kade omits command arguments, terminal
content, file paths, pairing credentials and device keys. A CLI prompt can
still display an invitation. Keep that output private.

Use these commands on the host. They use `KADE_SOCKET` or the default local socket. Each command writes JSON.

| Command | Result |
| --- | --- |
| `kade server status` | Connection state, host name, process epoch, host and client versions, protocol numbers, and build source when available. The epoch is a nonzero 32-digit lowercase hexadecimal boot ID. It changes on restart. |
| `kade server check` | The same report. Exit status is zero for `connected` on protocol 28 or `compatible` on protocol 23, 26, or 27. A failure gives advice and a nonzero exit status. |
| `kade server logs` | Up to 64 completed workspace commands in this host process. Each record has `unix_seconds`, `operation`, and `success`. The host keeps these records in memory. |
| `kade server diagnose > kade-report.json` | A report for sharing, even if the host is offline. It contains the connection state, versions, protocol numbers, advice, and available command logs. It omits the host name, epoch, build source, socket path, request arguments, environment, terminal contents, invitations, and credentials. |

If the state is `offline`, check `KADE_SOCKET` or `XDG_RUNTIME_DIR` and start the host. The CLI writes this report even when it cannot find the socket path. The connection and protocol check share a three-second deadline. A full connection queue or a late reply gives the state `unresponsive`. For `invalid_response`, check the service at the socket. For `incompatible`, compare `protocol` with `client_protocol`. A different version string alone does not cause a failure.

To inspect a remote workspace over Iroh, use `kade peer api request '{"op":"server.info"}' < host-key.txt` or request `server.logs`. Keep the full catalog private.

## Catalog

Send `C` with the payload `workspace`. The host sends one `m` message with the complete workspace. Each later `d` message describes changes since the previous message on that connection. Empty `h` frames keep the connection open.

The first message contains `epoch`, `revision` and ordered lists of `terminals`, `sessions` and `windows`. The `services` list contains available nonvisual blocks. The server omits it when empty. A terminal has a `name`, a persistent `block_id`, and a `process_id` for this run. It can have a `label` and an owning `session` even when it has no tab.

Each desktop tab represents a host window. A window has an `id`, a `layout` and an optional `session` ID. The layout lists persistent block IDs in `layout.blocks`. A block can appear in only one window in its session. Window titles and labels can repeat. Use IDs for lookup.

The host selects one active window per nonempty session and one for ungrouped windows. Check `is_active` on each window. The `focused_block_id` identifies a visible block. When present, `zoomed_block_id` selects that block for full view. These fields survive a host restart. They do not grant control of terminal input.

Each update has a `base` with the previous `epoch` and `revision`, a higher `revision`, and the new `focus`. Check the base before applying the update. Keep an omitted list unchanged. For each supplied list, read the rows in order. An integer copies that zero-based row from the previous list. An object supplies a new or changed row. Reject duplicate or invalid indices. Check the complete layout and session ownership before replacing the previous snapshot.

The optional `focus` contains the target `block_id` and the revision that requested focus. Ignore it on first connection. Apply each later request once. On reconnect, start with the new complete snapshot.

Check the [protocol number](#host-compatibility) in the first message before using the catalog.

The `undo_seconds` value gives the Undo period from 0 to 300 seconds. Zero disables Undo. The `split_policy` value is `anchor_only` or `auto_balance`. A [host reload](configuration.md#reload-host-settings) can change either field. Apply the supplied fields in each `d` message and keep the previous value for each omitted field.

The optional `host_name` gives clients a display label. It does not identify or authorize the endpoint. The `host_build` object reports the host version and, when available, its Nix source fingerprint.

A terminal viewer can send an `I` frame with raw user bytes. Normally the host gives that viewer input control and writes the bytes. [Size ownership](#terminal-size) is separate. When a viewer holds an explicit [control claim](#pane-control), the host ignores input from other viewers. An attachment that waits for control cannot take it by typing. An `i` frame still sends bytes only from the current controller. Use `i` for terminal replies.

For keyboard input, committed text, pointer events, wheel steps or a paste, send a `%` message with `applied` and `intent`. Count live output, synchronized output releases and resizes from zero after the initial screen or resume boundary. The host rejects a count above the number of events issued to this viewer or more than 128 events behind the host.

A desktop reports the same count in a `P` frame as an unsigned 64-bit integer in network byte order. Send zero when the screen or resume boundary is ready. Then send a report every 32 live updates, in order with input on that attachment. A report does not request control or acknowledge the end of history.

The host pauses terminal reads when it has published 64 more updates than the input controller has confirmed. It still processes input and control messages. It resumes reads when the controller catches up, control changes to a current viewer or the wait reaches five seconds. The input check still applies after the wait. Observers cannot pause a terminal.

For a paste that needs confirmation, ask the user first. After approval, send `Stage` with the original text, a new positive sequence number and the bracketed paste mode. Send `Confirm` with the same number and applied count on the same stream. The host checks the mode at admission. A replacement, loss of control or disconnect discards the pending paste. A confirmation cannot supply different text.

Send key presses, repeats and releases as `Key` events. The host uses the current terminal modes when it admits each event to the PTY queue. Send a focus request (`f`) before a press or repeat. Send a release on the original attachment without requesting focus. The host discards a release if the program no longer requests it.

```json
{"applied":0,"intent":{"Key":{"key":"a","action":"press","modifiers":1,"consumed_modifiers":1,"composing":false,"unshifted":"a","text":"A"}}}
```

The modifier bits are Shift (1), Alt (2), Control (4) and Super (8). Set `consumed_modifiers` to the subset that produced the layout text. Use `null` for unavailable `text` or `unshifted` values. Send committed input method text as `{"Text":"漢"}`. Send alternate scroll steps as `{"ScrollArrows":-2}` for two steps up. The host checks alternate scroll mode and limits each event to 64 steps.

Send `Mouse` with fractional column and row coordinates, the action and the modifier mask. The host uses its current cell size and tracking mode. Pointer movement without a button does not claim focus.

To order user input before input or a layout command on another stream, send an empty `&` frame first. The host echoes this frame after it processes all earlier input on that attachment. Focus notifications stay on their pane stream and need no reply. This confirms admission order only. It does not mean the shell has executed a command.

Send `H` with one byte, 1 for focus gained or 0 for focus lost. The host encodes the report only in mode 1004. The host checks the mode and the controller before it queues a report for the PTY. A report cannot take control.

Send `C` with the payload `activity` to subscribe to the highest-priority report for each live pane. A batch contains zero or more `a` JSON frames and ends with an empty `x` frame. Replace the previous batch after the ending frame arrives. Each record contains `pane`, `address`, `session_id`, `session`, `tab`, `title`, `program`, `program_name`, `activity`, and `summary`. The `address` identifies the host boot, block and process. Match all three to the live catalog before using a report. A replacement shell can have the same name. The `tab` property is null for panes outside host-created tabs. The `program` property is null if the report has no title or application name. The host sends reports in tab order. The Activity picker can sort them by priority or session. It sends empty `h` frames when the connection is idle.

The same subscription sends [background terminal metadata](program-status.md) even when no viewer has opened a screen. Each `m` frame identifies a process and reports its directory, title, foreground program, status, progress, ports and exit code. The `z` frame carries the epoch and revision of the full batch. Accept complete batches in revision order within the same server run. Clear omitted records when applying a batch.

Between batches the host can send a live `n` frame for an OSC 9 or OSC 777 notification. Its JSON object contains the pane name, its full process address and the notice title and body. Ignore a notification if the address differs from the current catalog. For a burst of notifications, the host sends the latest one from each pane, newest first. A new subscriber gets no earlier notifications.

Send `{"op":"server.events"}` in a `P` request to receive [workspace events](cli.md#subscribe-to-events-from-lua). The host confirms with an empty `r` frame. It sends one JSON object per `m` message and empty `h` frames when idle. Each terminal event has a display name in `pane` and an exact address in `process`. Compare the full address before acting on an event.

To watch TCP listeners, send `server.events` with the process address in `ports`. The watch ends when that process exits. The first `ports_changed` event and each change include `pane`, `process` and a `ports` array. See [pane listeners](cli.md#find-a-development-server).

## Commands

Send a JSON object in a `P` request. Use the `op` property to select an operation. The host rejects unknown command fields.

### Terminal addresses

Use `terminal.resolve` to turn a selector into a process address. Read `records[0].process` from its reply, or `records[0].terminal.process` from a launch reply. Pass the address directly in `terminal`. It contains three nonzero 32-digit lowercase hexadecimal IDs. The server rejects an address from an earlier run or a replaced shell, even if the new process has the same name.

This example uses `jq` to read the address and check who controls the terminal.

```sh
process=$(kade api request '{"op":"terminal.resolve","name":"main"}' | jq -c '.records[0].process')
kade api request "$(jq -nc --argjson terminal "$process" '{op:"terminal.control",$terminal}')"
```

Use the same objects for existing panes in layout edits, including `anchor`, `inherit_from`, `after`, `first`, `second` and the `blocks` array of a submitted layout. New terminal names are plain strings.

### Launches

Use 32 lowercase hexadecimal digits for tab, session, block, request and close IDs. Zero is invalid. Use session IDs in all requests. The CLI and Lua helpers resolve session names before sending commands. A tab keeps its ID when it moves between sessions or returns after Undo. Supply a separate, new `request_id` for each launch. Set `cwd` to an absolute directory on the host.

Omit `argv` for an interactive shell. For a program, put its executable name or path first in the array. Use a separate string for each argument. The executable must have a name. Later arguments can be empty. No string can contain a NUL byte. Kade preserves spaces and line breaks in each argument.

Both commands accept an `options` object with a string map `env`, a string `label`, and booleans `focus` and `keep_open`. The booleans default to false. With `keep_open`, a job stays visible after exit until the user presses Enter.

For `window.launch`, set `target` to an object with the fields below. The `id` field identifies the tab. For splits, `pane` identifies the new terminal.

| `kind` | Other fields |
| --- | --- |
| `new_window` | New `id`, optional `session` and optional `inherit_from` |
| `split` | Existing `id`, new name in `pane`, `anchor`, `direction`, and optional `percent` and floating `bounds` |

A new tab can inherit the current directory of a live terminal in the same session. Two ungrouped terminals can share a directory. If a named source is missing or has a different owner, the host uses its default directory. An expired process address fails. An explicit `cwd` takes priority.

Directions are `right`, `left`, `up`, `down`, and `best_fit`. Set `percent` to an integer from 1 to 99 for an exact share of the selected space. The value 50 requests equal halves. Omit it to use the host split policy. Use `x`, `y`, `w` and `h` for floating bounds.

For `window.launch` and `block.move`, an `anchor` can be one process address or an object with two process addresses in `first` and `second`. Two distinct addresses identify the smallest split that contains both panes. They must belong to the same tab and layer. Kade keeps the dividers inside this group. A new terminal inherits its directory from the first pane unless you set a directory.

### Service retries

The host keeps the last 128 successful `block.create` requests for up to 60 seconds. Retry with the same caller, request ID and arguments on the same host run. The host checks current access to the original block. If the block moved, the reply shows its current session. If the block is closed or hidden, the retry fails. Undo can make the same block accessible again. A retry while the service is still starting reports a conflict.

### Executable providers

On a Unix host, set `KADE_PROVIDERS` to the absolute path of a provider manifest in the host process environment. Start the host to load the manifest. Install only code that you trust to run as the host account. Keep the manifest, executables, and their directories under your control. The host resolves the configured absolute executable paths at startup. The provider uses the catalog and session lifetime of other service blocks. A host restart clears its blocks.

This manifest installs a provider named `health`. Each method declares the exact argument and result fields. Use `boolean`, `integer` for a signed 64-bit integer, or `string`. Names use up to 48 lowercase ASCII letters, digits, or hyphens and start with a letter. Provider names must differ from built-in names.

```json
{
  "version": 1,
  "providers": [
    {
      "name": "health",
      "executable": "/opt/kade-providers/health",
      "methods": {
        "status": {
          "args": {},
          "result": {"ready": "boolean"}
        }
      },
      "events": {"checked": {"ready": "boolean"}}
    }
  ]
}
```

The example executable can be an executable file at `/opt/kade-providers/health` with this content.

```sh
#!/bin/sh
IFS= read -r request || :
printf '%s\n' '{"version":1,"result":{"ready":true},"events":[{"name":"checked","payload":{"ready":true}}]}'
```

```sh
kade block types
kade block new --kind health
kade block call BLOCK external status
kade block close BLOCK
```

Use the block ID from `block new` in place of `BLOCK`. An installed provider has `kind: "external"`, a `name`, and `method_schemas` in discovery. To create the example through the API, set `provider` to `{"kind":"external","name":"health"}`. To call it, set `request` to `{"method":"external","name":"status","args":{}}`. Dynamic field schemas come from `block.types`. The workspace request schema describes the common envelope.

The host runs one process per call. It passes an empty environment, a working directory of `/`, no arguments, and a null standard error. Read one object such as `{"version":1,"method":"status","args":{}}` through EOF on standard input. Write one object with `version` and `result` to standard output. Close standard output and exit successfully. Both objects have a 16 KiB limit. The host accepts up to eight concurrent calls, each with a five-second deadline. The manifest has a 64 KiB limit, with up to 32 providers, 16 methods per provider, and 16 argument or result fields per method.

Each call has a process group. Keep any child processes in that group. The host stops the group when the call ends, when the client disconnects, when it releases the block, or during a clean host shutdown. The host checks the exit status and reply before it returns a result. The executable runs with the host account's filesystem and network permissions.

The optional manifest `events` object declares up to 16 event names.
Each declaration lists up to 16 fields and uses the same scalar types as
method fields. Local `block.types` replies show these declarations in
`event_schemas`.

A reply can have up to eight event objects in its optional `events` array.
Each object has a declared `name` and an exact `payload` object. For an event
with no fields, use an empty payload object. The host rejects the entire
reply if any event is invalid. The 16 KiB reply limit includes the array.
The host sends the method result to the caller and publishes the events
in array order if the block is still live. Include only fields that local
automation can read. See [provider events](events.md#provider-events).

Local connections can discover and use executable providers. Published peers have access to the built-in providers under their existing grants.

### Operation list

Each request must have an `op` field. The table lists the other fields.

| Operation | Required | Optional | Behavior and reply |
| --- | --- | --- | --- |
| `server.status` | None | None | Current server revision and counts of sessions, windows, terminals and services. |
| `session.inspect` | `id` | None | Session, active window and member IDs. |
| `session.focus_direction` | `direction`, `id` | `wrap` | Select a neighboring pane to the `left`, `right`, `up` or `down`. Return the [catalog version](#relative-focus). |
| `session.focus_next_pane` | `id` | `wrap` | Select the next visible pane in the active window. Return the [catalog version](#relative-focus). |
| `session.focus_previous_pane` | `id` | `wrap` | Select the previous visible pane in the active window. Return the [catalog version](#relative-focus). |
| `session.focus_next_window` | `id` | `wrap` | Select the next window in the scope. Return the [catalog version](#relative-focus). |
| `session.focus_previous_window` | `id` | `wrap` | Select the previous window in the scope. Return the [catalog version](#relative-focus). |
| `window.inspect` | `id` | None | Window, block IDs, layout, focus and zoom. |
| `block.types` | None | None | One row per provider with its view, methods and streams. |
| `block.list` | None | `session` | One row per block. Detached blocks have no location. |
| `block.inspect` | `block` | None | Block ID, owner, provider and placement. |
| `block.create` | `provider`, `request_id` | `session` | Starts a service and returns its block. |
| `block.assign` | `block` | `session` | Move a service into a session or clear the owner. Returns the block. |
| `block.method` | `block`, `request` | None | One provider-specific JSON result. |
| `block.stream` | `block`, `request` | None | Read a screen, file or tunnel. |
| `server.info` | None | None | One `m` record with the [host identity and protocol](#host-compatibility), then an empty `x` frame. |
| `server.logs` | None | None | One `m` record per [command log entry](#host-diagnostics), then an empty `x` frame. |
| `client.subscribe` | `client`, `subscription` | None | Use a unique client name. Set `subscription` to `control_only` or `with_interactions`. Register a desktop. In the second mode, answer each empty `I` poll with an `I` frame containing up to 16 [interaction events](desktop-control.md#report-desktop-interactions) in a JSON array. |
| `filesystem.worktrees` | `terminal` | None | One `m` record with up to 128 absolute Git worktree paths for the visible pane, then an empty `x` frame. |
| `terminal.list` | None | None | One `m` record with an array of processes. Each has a `terminal` binding with `name` and `process`, an OS `pid` and an `attachments` count. An empty `x` frame follows. |
| `server.events` | None | `ports` | Set `ports` to a terminal address for port updates. An empty `r` frame, then individual [workspace events](cli.md#subscribe-to-events-from-lua). |
| `terminal.ports` | `terminal` | None | One `m` record with an array of TCP listeners. Each entry has `port`, `pid`, and `process`. An empty `x` frame follows. |
| `client.list` | None | None | One `m` record per registered client name, then an empty `x` frame. |
| `client.action` | `request` | `client` | Set `request` to a [desktop action](desktop-control.md). An empty `x` frame if the client accepted the action. |
| `filesystem.resolve` | `paths`, `terminal` | `pointed` | Send up to 128 file names or paths. Set `pointed` to the zero-based index of the path under the pointer. One `m` record per regular file, then an empty `x` frame. Each record is a pair with the zero-based input index and the absolute host path. The pane supplies the working directory. An access error for the pointed file fails the request. |
| `filesystem.watch` | None | None | On protocol 28, wait for an empty `r`. Send `+` to add or `-` to remove an absolute UTF-8 path. Limit each stream to 1,024 distinct paths. Each `m` contains a path to read, first after registration and then on changes. Send an empty `x` to close. |
| `filesystem.preview` | `path` | None | Use an absolute path to a regular file up to 8 MiB. One `m` record with the byte count, the file bytes in `o` frames, then an empty `x` frame. |
| `filesystem.list` | `path` | `include_files` | Use an absolute path, `~` or a path below `~/`. Set `include_files` to request files. One `m` record with the resolved `path`, sorted directory `names`, optional `files`, and `truncated`, then an empty `x` frame. The two lists contain at most 128 entries in total. |
| `client.prompt` | `prompt` | `client` | Use `kind` (`input`, `choose` or `confirm`) with `label`. Add an array of `choices` for `choose`. For `field` and `pick`, see [the Lua options](desktop-control.md#show-a-picker). One `m` record with a `value` (string, boolean, array of IDs, or object with `text`) or a [`reason`](desktop-control.md#ask-a-question-from-a-host-script), then an empty `x` frame. |
| `terminal.run` | `request_id`, `wait` | `argv`, `cwd`, `options`, `session` | Start a terminal without a tab. One `m` record gives its `name` and `process`. With `wait: true`, the final `x` frame contains a four-byte exit status. |
| `server.wait` | `target` | `timeout_ms` | An `x` frame with a four-byte status when the target ends. A timeout returns an `e` frame with code 3. See [wait targets](#wait-targets). |
| `block.event` | `event`, `process` | None | Set `event` to `{"text":"hello"}` for literal UTF-8 (up to 64 KiB), or `{"key":…}` for a key event. An empty `x` frame confirms acceptance. |
| `terminal.control` | `terminal` | None | One `m` record with the current controller and the queue of waiting attachments. An empty `x` frame follows. |
| `terminal.resolve` | `name` | None | Resolve a handle, label, block ID or unique ID suffix. Return one `m` record with `name` and `process` for the terminal or retained job. |
| `terminal.capture` | `terminal` | `format`, `range` | Output in `o` frames, then an empty `x` frame. Formats are `text`, `vt` and `html`. The range is `history` by default. Use `screen` for visible rows or `{"to_cursor":{"screen_only":true}}` to [stop before the cursor](cli.md#capture-up-to-the-cursor). |
| `session.list` | None | `include_closed` | Set `include_closed` to `true` to include names reserved for Undo. One `m` record per session with `id` and `name`, then an empty `x` frame. |
| `session.closed` | None | `client` | List sessions the caller can restore. Each `m` record has a `session` with its ID and name, and a `selection` for targeted Undo. An empty `x` frame ends the list. |
| `session.create` | `id` | `initial_windows`, `name` | Use a lowercase UUID without hyphens. One [session creation record](#session-creation), then an empty `x` frame. |
| `session.rename` | `id`, `name` | None | One `t` record with the session, then an empty `x` frame. |
| `session.delete` | `id` | None | The session must be empty. An empty `x` frame. |
| `session.move` | `id` | `before` | An empty `x` frame. Omit `before` to move the session to the end. |
| `window.create` | `id`, `layout` | `before` | Supply a complete split layout. One `t` record with the host tab for those live panes, then an empty `x` frame. |
| `window.build` | `request_id`, `session`, `window` | `inherit_from` | Start a new window and all its terminals. One [window build record](#window-build), then an empty `x` frame. |
| `window.split` | `layout`, `request_id`, `target` | None | Start all terminals beside a pane or group. One [window build record](#window-build), then an empty `x` frame. |
| `window.launch` | `request_id`, `target` | `argv`, `cwd`, `options` | One [placement record](#placement-replies). The host rejects a new launch that reuses an occupied tab ID or terminal name. |
| `window.resize` | `id`, `resize` | None | Set `resize.mode` to `pane` with `pane` and a signed `amount` in percentage points, or `divider` with `first` and `second` in layout order and a `ratio` from 0.01 to 0.99 for the first child. Use `balance` to give adjacent columns equal widths and stacked rows equal heights. A `t` record with the saved `epoch` and `revision`, then an empty `x` frame. The host publishes updated geometry in the workspace catalog. |
| `window.focus` | `window` | None | Select a window in its session. Keep its focused block and zoom. One `t` record gives the saved epoch and revision. |
| `block.focus` | `block`, `window` | None | Select a visible block in its window and clear zoom. Return the committed revision in a `t` record. |
| `block.zoom` | `block`, `window` | None | Select a visible block and show it alone. Return the committed revision in a `t` record. |
| `block.detach` | `block`, `from` | None | Remove the placement. Keep the process and session. An empty tab closes. |
| `block.place` | `axis`, `block`, `to` | None | Set `axis` to `x` or `y`. Place the block in a tab with the same owner. A `t` record gives the updated tab. |
| `block.close` | `block` | None | Stop an unplaced block. This operation has no Undo. |
| `window.layer` | `edit`, `id` | None | Set `edit.mode`. Omit `pane` for `minimize_all`. Choose `float` to create a group or `bounds` to set its rectangle. Both require `bounds`. Other modes are `dock`, `raise`, `minimize` and `minimize_all`. A member identifies its entire group. |
| `block.move` | `from`, `pane`, `request_id`, `to` | `focus` | Set `to` to `{"kind":"new_window","id":"…"}` or `{"kind":"split","id":"…","axis":"x"}`. A split can specify `anchor`, `side` and `ratio`. Returns one [placement record](#placement-replies). |
| `block.swap` | `at`, `first`, `request_id`, `second` | None | Exchange two placed blocks in one or two windows in the same session. Returns the saved `epoch` and `revision` in a `t` record, followed by an empty `x` frame. |
| `window.arrange` | `id`, `pane`, `placement`, `target` | None | Set `placement` to `left`, `right`, `above`, `below` or `swap`. Move a pane next to the target in the same tab. The host saves the split and floating group changes together. A swap requires both panes to be in the main layout or in the same floating group. The host sends a `t` record with `epoch` and `revision`, then an empty `x` frame. |
| `block.rename` | `terminal` | `label` | Set `label` to `null` to clear the name. A `t` record with the saved `epoch` and `revision`, then an empty `x` frame. |
| `window.files` | `at`, `id` | `content` | Save a [file layout](#file-layouts) or remove the last file. Returns a `t` record with the committed catalog version, then an empty `x` frame. |
| `window.rename` | `id` | `name` | Omit `name` to resume automatic titles. An empty `x` frame. The tab keeps its ID, panes, and layout. |
| `session.close` | `at`, `close`, `id` | `client`, `guard` | Supply the session ID, a new close ID, and the catalog version you used to select it. The host hides the session and its terminals for the Undo period. |
| `window.move` | `selection` | `before` | Move the selected windows in catalog order. At least one selected window must share a session with `before`. Ungrouped windows form one group. |
| `window.transfer` | `selection` | `session` | Return a `t` record for each window in its new session. |
| `window.close` | `at`, `close`, `selection` | `client`, `guard` | Close the selected windows as one Undo entry. |
| `window.close_blocks` | `at`, `close`, `source`, `terminals` | `client` | Supply a nonempty list of distinct terminals from one tab. The host hides all selected panes in one revision. A failed edit hides none. |
| `client.resolve_undo` | `selector` | `client` | Find one close in the caller's retained history. Use `"latest"` or `{"window":"ID"}`. The host returns one `m` record with the close commit `version` and, for a window lookup, the `window` ID. The lookup does not restore the close. |
| `client.undo_close` | `target` | `client` | Select one `resolved`, `session`, `selection`, or `blocks` target. For `resolved`, pass the full lookup record. Reuse the target on retry. One Undo restores all surviving shells in the group. The host returns one `t` record with `version` and `windows` in host order. A window lookup limits the reply to that window. An empty session has an empty array. |

The host keeps a close history for each client on each authenticated device. The history covers all sessions. Use the same `client` ID for close and Undo. Omit it for the shared command line history on that device.

For each new close, use a new nonzero `close` ID of 32 lowercase hexadecimal digits. Copy the catalog's `epoch` and `revision` into the `at` object. For `window.close`, supply a nonempty array of window IDs in `selection`. For `window.close_blocks`, set `source` to the ID of the window that contains all selected terminals.

For `session.close`, the selected session must have stayed open since `at`.

- Omit `guard` or use `"guard":"membership"` to close a reviewed session. Review it again if its tab or resource membership changed. Focus, labels, and divider sizes can change before the close.
- Use `"guard":"selection"` to close the session by ID even if its membership changed. The CLI uses this guard for `kade session close`.

Choose what the host must check before it accepts a new `window.close`.

- The desktop sends `"guard":{"contents":{...}}` for a reviewed close. Each key is a selected window ID. The value contains its `session` ID or null and its `terminals`, a list of process addresses in layout order. Supply one entry for each selected window. The host refuses a change to any owner or process. Edits to other windows can proceed.
- Use `"guard":"catalog"` to reject any change to the catalog since `at`.
- To close by ID even if the contents changed, use `"guard":"selection"` or omit `guard`. The CLI uses this rule for `window close`.

If the host rejects a changed selection, refresh the catalog and review the targets again. Keep the original guard on a lost-reply retry. The host checks for an exact retry before it checks the live resources.

The three close operations return one `t` record with `close`, the commit `version`, and `undo_before_ms`. An empty `x` frame ends the reply. The Undo period starts after the close saves. If the reservation is still open, `undo_before_ms` gives the time from the host's start of this request attempt to the reservation deadline. The host rounds this value down to whole milliseconds. Add the offset to the local time before sending the attempt to get a conservative local deadline. A null value confirms the close without an Undo offer.

After a lost reply, retry the same close with the same `at`, `close`, `client`, and targets. Target lists can use a different order. The host keeps its latest 128 committed group closes across all clients. A retained close ID with different arguments or a different caller fails. An exact retry returns the original close and commit version. The host computes the offset for the retry from the original reservation deadline. After expiry or Undo, the offset is null. After a close leaves the history, its original catalog version is too old to submit the close again.

To undo the close of a specific tab, first call `client.resolve_undo` with `{"selector":{"window":"ID"}}`. Use its reply as `target.resolved` in `client.undo_close`. If you have the original close ID, use `target.selection` for tabs or `target.blocks` for panes. For a session, pass `{"id":"…","close":"…","at":{"epoch":"…","revision":1}}` in `target.session`. Use the fields from the original close or the `selection` record from `session.closed`.

A retry of the same group Undo returns the original revision and windows while the result remains in history and the restored resources are present. A later close of the session or of a restored pane cancels the old Undo reply. The host keeps up to 128 Undo replies. A restart clears the replay history. The host rejects group closes and session Undo requests from previous epochs.

For `window.move`, omit `before` to append the windows. For `window.transfer`, omit `session` to remove the windows from their session. This request moves two windows to the end.

```json
{"op":"window.move","selection":["11111111111111111111111111111111","33333333333333333333333333333333"],"before":null}
```

The host can send empty `h` frames while it waits for a job.

### Relative focus

The host uses the active window and focused pane of the selected scope at the time of the edit.
Set the required `id` field to a session ID for a named session or to `null` for ungrouped windows.
An unknown session or a scope without windows causes an error.

```json
{"op":"session.focus_direction","id":"11111111111111111111111111111111","direction":"left","wrap":true}
```

This request selects the next ungrouped window.

```json
{"op":"session.focus_next_window","id":null}
```

Pane steps visit tiled panes first, then visible floating groups from back to front.
Within each layer, the first child of a split comes before the second.
Pane steps skip minimized groups and keep the order of floating groups.
A directional step selects the nearest pane that overlaps the current row or column.
If two panes are equally close, the pane in front wins.
The host uses the initial window size of 1120 by 720 logical pixels and the saved positions of floating groups.
Moving to a different pane clears zoom. Window steps follow the host display order within the scope.
Each window keeps its own selection and zoom. Focus changes do not transfer terminal control.

By default, focus stops at the edge. Set `wrap` to `true` to continue from the opposite edge.
If no other target is available, the operation succeeds and the revision stays the same.
A `t` record contains the resulting `epoch` and `revision`. An empty `x` frame ends the reply.
Each request takes one step. If you lose a reply, check the selection before you send another request.

### Session creation

Omit `initial_windows` or pass an empty array to create a session with no windows.

Each item in `initial_windows` creates one window. Omit `id` to let the host allocate a window ID. Omit `name` for an automatic window title.

Use `cwd`, `argv`, and `options` at the window level to start a single terminal. These fields work as they do in `window.launch`. To start a tiled layout, put those fields inside each `pane` and set `layout` at the window level.

```json
{
  "name": "Build",
  "layout": {
    "split": {
      "axis": "x",
      "ratio": 0.6,
      "first": {"pane": {"argv": ["vi", "Makefile"]}},
      "second": {"pane": {"options": {"label": "Shell"}}}
    }
  }
}
```

Each child of a `split` can contain a `pane` or another `split`. Use axis `x` for left and right or axis `y` for top and bottom. The ratio gives the first child a share from 0.01 through 0.99. Omit `argv` in a pane to start the default shell.

The last window becomes active by default. To keep an earlier window active, set `options.focus` to `false` on the first pane of each later window. A pane with `options.focus` set to `true` overrides that setting in its window. The first window is active if all windows opt out. In each window, the first pane has focus by default. If several panes request focus, the last such pane in layout order has focus.

The host commits the session and all initial windows in one revision. If a launch or save fails, the host leaves the workspace as it was and stops the acquired processes. A program can still change files before it stops.

The `t` record contains `id`, `name`, `version`, and `initial_windows`. For an empty session, `initial_windows` is an empty array. The version contains the host epoch and the committed revision. Each initial window record has a `window` ID, the first `terminal` binding, and `additional_terminals` for any remaining panes. The reply lists windows in request order. It lists bindings in layout order, with the first child of each split before the second. After a restart, default shells keep their block IDs. Explicit foreground jobs use the lifetime and recovery rules of `window.launch`.

To retry, send the same session ID, name, and initial windows in the same order from the same authenticated caller. A matching retry can wait for an in-progress create or return its original receipt. The receipt describes the original commit, even after the session is renamed or closed. The retry changes no workspace state. The host rejects different arguments for the same caller and ID while the create is pending or its receipt is available.

The host keeps up to 128 creation receipts for up to 60 seconds in the current host run. A different caller cannot read a receipt. If the host has no receipt for the caller, an ID that is open, in use by another create, or reserved for Undo causes a conflict. After the retry period or a restart, use the catalog to check the current state.

### Window build

Use `window.build` to start all terminals for a new window in one revision. Set `session` to an open session ID or to `null` for the ungrouped workspace. The `window` object uses the same [terminal and split layout fields](#session-creation) as one item in `initial_windows`.

Set `inherit_from` to a live process reference to use that terminal's directory for panes without a `cwd`. The source and destination must be in the same session for directory inheritance.

The window becomes active by default. Set `options.focus` to `false` on its first pane to keep the active window, or set it to `true` on a pane to select that pane and activate its window. The last explicit focus request in layout order takes effect. The window always becomes active if its scope has no active window.

Use `window.split` to start all terminals beside an existing pane or group in one revision. Use the split target fields from `window.launch`. The `pane` field gives the first new terminal its name. The host adds a numeric suffix to this name for each following terminal. The `layout` object uses the same `pane` and `split` fields as an initial window layout. The `percent` field sets the share for the whole new layout. Each pane without a `cwd` uses the working directory of the primary anchor. The split keeps the current selection unless a pane explicitly requests focus.

The `t` record contains `session`, the committed `version`, and `window`. The window record contains its `window` ID, the first `terminal` binding, and `additional_terminals` when there are more panes. The bindings follow layout order. If a launch or save fails, the host stops the acquired processes and publishes no change. A program can change files before it stops.

After a lost reply, send the same request from the same authenticated caller. A matching retry waits for an in-progress build or returns its original receipt, even if the window closed. The host rejects changed arguments for that key while the request is pending or the receipt is available. The host keeps up to 128 build receipts for up to 60 seconds in the current host run. Check the catalog after that period or a host restart.

### Error codes

An `e` frame starts with one unsigned byte. The remaining bytes are an optional UTF-8 message for display. Use the code to select the action. The message can change. Reject missing or unknown codes and invalid UTF-8.

| Code | Meaning |
| --- | --- |
| 1 | The operation failed. |
| 2 | The request is invalid. |
| 3 | The wait reached its deadline. The target stays open. |
| 4 | The terminal does not exist. |
| 5 | The workspace or terminal does not support this operation. |
| 6 | The terminal attachment closed. |
| 7 | The process identity changed. Stop sending input. |
| 8 | The host restarted. Read the new catalog. |

A child exit status of 124 in an `x` frame is a completed wait. Only code 3 in an `e` frame indicates a wait timeout.

A negative launch receipt uses the same payload in a `-` frame. Only a complete, valid negative receipt proves that the launch did not commit. If the reply is missing or damaged, look up the original request ID.

### Placement replies

A launch or move returns one `t` record and an empty `x` frame. The record contains the destination tab, the `terminal` binding (`name` and `process`) and the catalog `version` (`epoch` and `revision`). Use the version to tell when the catalog includes the change.

For `block.move`, supply a new `request_id` and the exact process in `pane`. Set `from` to its tab ID or to `null` for a detached block. A split can use the same tab ID or another tab in the same session. Set `to.anchor` to another process or a group of two processes in the destination tab. Use `{"boot":"…","block":"…","process":"…"}` for each process. The host also accepts `after` for `anchor`. Supply only one of these fields. The default is the first other block in `layout.blocks`.

| `to.axis` | `to.side` of `before` | `to.side` of `after` (default) | `to.ratio` |
| --- | --- | --- | --- |
| `x` | Move left | Move right | Share of the left block |
| `y` | Move up | Move down | Share of the upper block |

Use a ratio from `0.01` to `0.99`, or omit it to use the host split policy. For example, `"axis":"y","side":"after","ratio":0.6` gives the moved block the bottom 40 percent. The host changes the layout and size in one revision. The process stays live. The host closes an empty source tab.

The block joins the anchor's layer. If the block had focus, the host activates the destination tab and raises the destination group. To keep the existing selection when moving between tabs, set `focus` to `keep`. The default is `follow`. A change of tab or layer clears zoom on the moved block. An unfocused block can join a minimized group without making it visible.

### Swap two blocks

Use the catalog's `epoch` and `revision` in `at`. For `first` and `second`, give a `window` ID and a `process` object with `boot`, `block`, and `process` IDs. Both blocks must be placed in their specified windows. The two windows must belong to the same session or both be ungrouped.

The host exchanges the two positions in one revision. Window IDs, window order, split sizes, floating group bounds, and processes stay the same. If the focused block in the active window moves, focus follows it and reveals its destination group if minimized. Moving a zoomed block to a different window or between docked and floating positions clears its zoom.

Use a new `request_id` for each swap. After a lost reply, send the same request with the same caller, ID, and arguments. The host keeps the last 128 successful swap replies for up to 60 seconds. An exact retry returns the original revision during that interval.

For a new request, the host swaps the current positions of the two processes. Each process must still be in its specified window. The host accepts changes to other panes, dividers, and floating groups since `at`. A failed save leaves both placements and the revision intact.

The host keeps up to 128 successful move receipts for up to 60 seconds. To retry a lost reply, send the same request ID and arguments from the same caller on the same host run. The host returns the original record even if the pane moved again. It rejects changed arguments for a retained ID. Check the catalog for the current placement. Use a new ID for each new move.

The desktop can start and attach to a terminal in one operation. It sends an `@` frame with `protocol`, `epoch`, `request_id` and an `action`. For `mode: "create"`, the action contains `target`, `cwd` and the initial `grid` as an array of eight bytes. The host returns an `@` message with the same `request_id` and the placement record in `placement`. The next frame is the terminal cursor. Check both before sending input.

A `-` reply means the host refused the launch. If the reply is incomplete, use `mode: "resolve"` with the original `tab` ID and `pane` name and the same request ID. The host checks the caller, the process and its current placement. A successful lookup attaches a viewer. A failed lookup never starts a new shell.

### Wait targets

Send `server.wait` to wait for a pane process, tab, or session. Choose one target.

| Target object | Completion |
| --- | --- |
| `{"kind":"terminal","terminal":{"boot":"…","block":"…","process":"…"}}` | Kade returns the direct child's exit code. If no other process holds the terminal open, Kade processes the final output first. Otherwise, a descendant can still write after the wait ends. |
| `{"kind":"window","id":"WINDOW_ID"}` | The tab leaves the catalog, including when its last visible pane closes in another tab. The status is zero. |
| `{"kind":"session","id":"11111111111111111111111111111111"}` | The host closes or deletes the session. The status is zero. Use the ID from `session.list`. |

Omit `timeout_ms` to wait without a time limit. An unsigned whole number sets the time limit in milliseconds. Zero checks for completion immediately. A timeout leaves the target open. A tab or session must be open when the wait starts. A close ends the wait even if another client uses Undo. A tab or session wait sends an empty `h` frame after registration. Clients can ignore all heartbeat frames.

```sh
kade api request '{"op":"server.wait","target":{"kind":"session","id":"11111111111111111111111111111111"},"timeout_ms":30000}'
kade api request "$(jq -nc --argjson terminal "$process" '{op:"terminal.capture",$terminal,range:{to_cursor:{screen_only:true}}}')"
```

## Addressed terminal attachment

Each terminal stream starts with operation `0xe1`. Send the operation byte, an address flag, the IDs for that flag and the request body. The host rejects a bare operation. Each ID is a nonzero 128-bit integer in network byte order.

| Flag | IDs | Allowed operations |
| --- | --- | --- |
| 0 | None | First lookup with `D`, `F` or `a` |
| 1 | Boot, block, process | Exact attachment with `D`, `F`, `R` or `a` |

Use `a` to attach a plain terminal. Resume (`R`) always requires all three IDs.

The host replies with `0xe1` and all three IDs before the usual stream. Check the IDs before sending input. If the host rejects the lookup or the reply is lost, the desktop stops. It does not repeat the request by terminal name.

After a host restart, read the new `epoch` and `process_id` from the live [catalog](#catalog). Check that the epoch changed and the `block_id` is the same. Use flag 1 with all three IDs. A block ID alone cannot identify a running shell.

## Terminal size

The desktop and interactive CLI send an `S` frame to fit the terminal to the input controller. When no viewer controls input, the first ready desktop split can set the size. An explicit input observer stays passive. A viewer that receives a snapshot must acknowledge it with `g` before its size takes effect.

To size a terminal independently, report the grid with `s` and send a `Z` frame with one action byte. Use 0 to request size control, 1 to take it or 2 to release it. The host replies with a `z` frame. State 0 means released, 1 means waiting and 2 means in control. The host sends another state when ownership changes. A size claim applies only to this attachment and never grants input control.

A request waits while another viewer owns the size. On release or disconnect, the most recent remaining take has priority, followed by the most recent request. Send `S` to return to automatic sizing.

Both `s` and `S` carry eight bytes. Send rows, columns, cell width in pixels and cell height in pixels as unsigned 16-bit integers in network byte order. The host reports applied size changes with `s`.

## Pane control

The `terminal.control` record contains `controller` and `waiting`. The `controller` is null when there is no controller. Otherwise it contains `kind`, either `automatic` or `explicit`, and `attachment`. The numeric `attachment` identifies a connection within the current lifetime of the pane terminal. The `waiting` array lists attachment identifiers in the order in which they can receive control.

Attach to the pane with `F` to watch it without taking control. On that connection, send `C` with a one-byte action followed by a 16-byte client key. Action 0 requests control, 1 takes control, and 2 releases the claim. Keep the attachment open to hold a claim.

Use the same client key for all claims on an attachment. The host ignores a change of key. If you repeat a request, you keep your place in the queue. Reuse the key when reconnecting. The newer attachment replaces the older one, even if the old connection is still open.

A disconnected waiter keeps its place during a reconnect. The host skips absent waiters when it transfers control. When the last waiter leaves or cancels, automatic control follows focus again. An explicit controller keeps control until release, disconnect, or a new take.

The host keeps up to 32 waiting entries per pane. If the queue fills, the host drops the oldest disconnected entry first. The host also keeps up to 32 recent client identities to reject late claims. If the host can no longer check the first claim from an old connection, it closes that attachment. Reconnect and repeat the claim with the same key.

If the original controller disconnects and the temporary controller also disconnects, the original controller has priority when both return. A new explicit take or a release by the current controller cancels the saved claims. A returning controller must then wait or take control explicitly.

The host sends `c` frames with a one-byte state. State 0 means the attachment watches the pane. State 1 means it waits for control. State 2 means it controls the pane. These updates report the state of the attachment that sent the claim.

To watch the pane-wide state, send an empty `W` frame on an attachment. The host sends a `G` frame with the same JSON as `terminal.control`. The host sends the current state first, then sends a new frame when the controller or the queue changes. A slow attachment can miss intermediate states. Watching control does not claim it.

## Tab layout

The reply to a layout edit contains a `t` record with the saved `epoch` and `revision`. An edit that keeps the same layout returns the current revision.

Use `window.create` to place detached terminals in one tab. Send a new 32-digit lowercase hexadecimal ID and a complete layout. All terminals must belong to the same session. Each terminal can belong to only one tab. If a tab already owns the exact set, the host returns that tab. The host rejects an overlap with part of a tab.

A window layout has a `name`, an ordered `blocks` array and a split `tree`. Use terminal addresses in the request. The host returns persistent block IDs in each window reply and catalog. Match these IDs with `terminals[].block_id` to get the current name and process. A pane node uses `{"k":"p","i":0}`. The index starts at zero. A split node uses `k: "s"`, direction `d`, first-child ratio `r`, first child `a`, and second child `b`. The `floating` array lists groups from back to front. Each has a pane index `i`, optional additional pane indices `s`, bounds `b` and an optional minimized flag `m`. Up to 12 panes can float across all groups.

Direction `x` arranges the children side by side. Direction `y` stacks them. The ratio ranges from 0.01 to 0.99. Every pane index must occur exactly once.

A split with `"e": true` keeps adjacent rows or columns equal as panes open and close. In this case, Kade uses the pane counts to calculate the exact ratio. For example, the first of three equal columns takes one third of the width. A manual split with `"r": 0.33` and no `e` uses exactly 33 percent.

```json
{
  "op": "window.create",
  "id": "12345678123456781234567812345678",
  "layout": {
    "name": "Work",
    "blocks": [
      {
        "boot": "11111111111111111111111111111111",
        "block": "22222222222222222222222222222222",
        "process": "33333333333333333333333333333333"
      },
      {
        "boot": "11111111111111111111111111111111",
        "block": "44444444444444444444444444444444",
        "process": "55555555555555555555555555555555"
      }
    ],
    "tree": {
      "k": "s",
      "d": "x",
      "r": 0.65,
      "a": {"k": "p", "i": 0},
      "b": {"k": "p", "i": 1}
    }
  }
}
```

[Architecture and terminal streams](architecture.md)
