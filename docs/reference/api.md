# Workspace socket API

Kade exposes each local workspace through a private Unix domain socket on Linux and macOS. A local process with access to the socket can read and control its terminals. See [File locations](configuration.md#file-locations) for the socket path.

Each frame starts with a one-byte operation and a four-byte unsigned payload length in big-endian order. A frame carries up to 16,384 bytes.

Use one frame for a JSON message up to 16,384 bytes. For a longer message, send the same operation with an empty payload. Send the JSON in nonempty `i` frames and finish with an empty `x` frame. Each chunk except the last must fill a frame. The maximum message size is 2 MiB. This rule applies to commands, JSON reply records and catalog messages. A record terminator is separate from the final command status.

## JSON command-line API

`kade api request COMMAND_JSON` runs a workspace command through the local socket. `kade peer api request COMMAND_JSON` runs the same command through Iroh. Pass the host public key to `kade peer` on standard input. Both return one JSON object with `records`, `output` as an array of bytes, and `code`. Use a socket client for the long-running `client.subscribe` and `server.events` streams.

Use `kade api methods` to list the operations and protocol version of the CLI build. Run `kade api schema` for the JSON Schema of all requests, or `kade api schema window.launch` for one operation. These commands work offline. The schema describes the JSON format. The host also checks resource limits, ownership and the current workspace state.

Both JSON CLI commands require an object with an `op` field. The CLI checks the object before it connects. An invalid request prints `bad_request` and exits with status 1. An unsupported `op` prints `method_not_found` and exits with status 3. The diagnostic can name a supported field or describe its rule. It omits raw keys and values from the request.

`api catalog` returns one catalog snapshot. `api watch` prints each new snapshot as a separate JSON line. The local socket or the Iroh publisher checks access for each connection.

```sh
kade api request '{"op":"terminal.resolve","name":"main"}'
kade peer api watch < host-key.txt
```

Use `kade peer shared REQUEST_JSON` with the public key of your home host. The `hosts` operation reads the shared host list.

Use `edit_hosts` with an `edits` array to change one or more entries. Use `{"edit":"save","id":"…","name":"Build box"}` to save an entry. For a private route, add the encoded address in `route`. If you omit `route`, the client uses public key discovery. The host rejects unknown entry fields and addresses for a different key. Use `{"edit":"forget","id":"…"}` to remove an entry. The host applies the edits together if the final list has at most 128 entries. A directory entry gives no access to a host.

## Host compatibility

Protocol 27 is the current workspace protocol. The CLI can use the operations below on a running protocol 23 or 26 host. The same rules apply through a local socket and through an authorized Iroh publisher.

| Resource | Operations on protocols 23 and 26 |
| --- | --- |
| Catalog | `api catalog`, `api watch`, and `window list` |
| Server | `server.info`, `server.logs`, `server.status`, and `server.wait` |
| Session | `session.inspect`, `session.list` for open sessions, `session.create` with no initial windows, `session.rename`, `session.delete` for an empty session, and `session.move` |
| Window | `window.inspect`, `window.launch`, `window.focus`, `window.rename`, `window.move`, `window.transfer`, `window.resize`, `window.layer`, and `window.arrange` |
| Block | `block.list`, `block.inspect`, `block.event`, `block.rename`, `block.focus`, and `block.zoom` |
| Terminal | `terminal.list`, `terminal.resolve`, `terminal.capture`, and `terminal.run` |

The remaining workspace API commands require protocol 27. Examples include guarded close, Undo, `block.move`, `block.swap`, relative focus, and session creation with initial windows. Desktop workspace connections and the interactive `kade tty` command require protocol 27. Host updates, configuration reloads, and saved layout formats have separate version checks.

The host reports its own protocol in `server.info` and catalog snapshots. An older host returns its original records. For example, `session.create` on an older host returns the session ID and name.

To check the host on the connection that will carry a command, send a `?` frame with an unsigned two-byte protocol number in big-endian order. The host replies with a `?` frame. Its JSON object contains `protocol`, `epoch`, `host_name`, and `host_build`. Read `protocol` first. A host closes the stream if the probe uses a different protocol.

The CLI first probes for protocol 27. When the host reports protocol 23 or 26 and the command supports it, the CLI opens a new stream to the same endpoint. The new stream must confirm that protocol and the original `epoch` before the CLI sends one command. The publisher checks the device's access on each stream.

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
| `kade server check` | The same report. Exit status is zero for `connected` on protocol 27 or `compatible` on protocol 23 or 26. A failure gives advice and a nonzero exit status. |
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
