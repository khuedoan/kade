# Kade architecture

The desktop renders local and remote terminals. The CLI starts the workspace server and sends commands to it. The clients share the Rust session model, terminal emulator, and protocol.

## Terminal identity and ownership

A block ID identifies a resource even when it has no view. The registry stores the owner and the resource. A tab keeps its ID when it moves to another session. The host updates the owner of each block in the same revision as its window. Detaching a block removes its placement. The process and owner stay the same. Ungrouped terminals belong to the default workspace.

Each session owns its windows and focus history. `SessionScope` distinguishes an ungrouped window from a window in a named session. The host keeps one order across sessions. For example, if the order on disk is A1, B1, A2, moving B1 into A puts it between A1 and A2. Only display order groups windows by session.

A move preserves the order in which the selected windows appear in the catalog. In this example the catalog shows A1, A2, B1. If you move A2 and B1 before A1, then transfer B1 into A, the result is A2, B1, A1.

The server publishes one immutable workspace. A reader takes a reference under a short lock. A writer stages an edit against the last published version. When a change needs a save, the writer saves that draft before it publishes the new version and sends events. A failed save discards the draft. The writer saves the layout and its local tunnel records in one SQLite transaction. A slow save allows inspection, attachment and input on the previous revision.

A launch reserves its caller, request arguments, terminal identity and any new window slot. It starts the process outside both locks. A second request with the same identity and arguments waits for the result. Window launches and detached jobs use separate sets of request IDs and receipts. The writer checks session membership and the split anchor again before publication. A cancelled launch stops the process and releases its keys. Its terminal worker starts only after the commit.

When you create a session with initial windows, the host reserves all the slots together. It publishes the session and its windows in one revision. If any start or the save fails, the host stops the new processes and releases the reservations. A program can still change a file before the host stops it.

The host closes one or more tabs in one edit. A close ID identifies the group for Undo. The host reserves closed resources for Undo. Each client has one close history on a host, across all sessions. An explicit restore request identifies a reservation. The session model remembers the order of sessions, tabs and blocks by ID. It restores an item after its nearest surviving predecessor, or before its nearest surviving successor. A new shell can reuse a name without becoming an anchor for the old shell.

The client offers Undo after it has both the close reply and a catalog that omits the selection. It keeps the original deadline across a reconnect to the same host run. The client waits for the committed revision before it attaches a restored window. If another client moved or closed a required block before that revision arrived, the waiting client discards its pending input. A disconnect or host restart also clears that input.

A new host run gets a new boot ID. Each terminal has a separate process ID. The host checks the name, block ID and process ID before it starts a shell. Live layouts, saved layouts and Undo records all use block IDs. The catalog identifies placed terminals by block ID. Commands such as `kade window list` show the current terminal names. A command can resolve a name once. The desktop and Lua handles keep the exact process address for later requests. An exit callback can remove only the process that registered it.

A workspace view opens a terminal from the process address in the live catalog. The client checks the boot ID, block ID, and process ID before it sends input. A move or rename keeps the connection valid. A replacement process cannot receive input for its predecessor. After a restart, the client accepts a new process ID only when a live catalog reports the same block on a new boot. It can check hidden panes without opening their terminal streams.

After a connection change, the desktop waits for a new catalog and discards input from older connections. It does not resend keystrokes after an uncertain write. If a launch reply is lost, the client uses the original launch ID for a read-only lookup. The host keeps separate launch receipts for local commands and each authenticated remote device. A request ID belongs to a single launch. The host checks the arguments on a retry. See [host discovery and retries](api.md#host-compatibility).

Each catalog version pairs the host epoch with a revision. Compare revisions only within one epoch. The first catalog message sends a complete workspace. Later messages refer to unchanged rows of the previous revision on that stream. The client checks the base revision, block owners and layout before publishing an update. The wire format keeps `epoch` and `revision` at the top level. On disconnect, the client keeps the last version for late replies and drops pending layout edits. Only a live subscription can authorize a new host layout edit. Each layout reply contains the saved version. The client does not repeat the edit.

The hub shares one catalog subscription and one activity feed among views of the same host. The server engine installs one complete host catalog before it updates the session feeds. Each session engine keeps the current immutable `SessionSnapshot`, terminal metadata, and viewer attachments. It reuses a snapshot across edits to other sessions. A structure feed follows the windows and block locations of one session without opening terminal streams. The [headless client test](https://github.com/khuedoan/kade/blob/master/crates/cli/tests/workspace/headless.rs) drives two servers through the public client API.

The host owns the terminal grid. It starts the PTY and emulator with the grid and cell dimensions from the desktop. A bound reconnect cannot fall back to a name lookup.

## What stays alive when a view closes?

| Resource | Owner | Lifetime |
| --- | --- | --- |
| Shell and terminal grid | Host | A shell can start before it has a tab and can continue with no viewers. Each shell is detached or belongs to one tab. Closing the tab starts the Undo period. |
| Catalog and program activity | Desktop client | All windows on one host share a subscription to each stream. The last window on that host releases both. |
| Terminal viewer | Window | The window keeps the visible panes and up to four recent panes. Switching hosts releases all viewers on the previous host. |
| Preview, selection, zoom and scroll position | Window | These belong to one view. A local pane number cannot identify a process on the host. |
| Manual port forward | Desktop client | Windows on the same host share a listener. A user can stop it from either window. |
| Reverse port forward | Publisher | The listener needs a live, authorized connection to its destination. It cannot survive that connection. |

## Who owns state in the desktop?

`Desktop` is one machine in a window. It has one field for each feature and coordinates changes that cross them, such as a click that moves focus, closes the search field and reports focus to the host.

| Type | Owns |
| --- | --- |
| `WorkspaceView` | The host view, viewport, terminal screens, focus, and pending Undo input |
| `Machines` | The link to the other machines in the window and the access policy |
| `InputState` | Held keys, text composition, pointer presses, drags and shortcut prefixes |
| `Grid` | Where the visible blocks were last drawn, and the next redraw |
| `Overlay` | The palette and the tab overview |
| `Sidebar` | Which list is open, reveal and swipe state |
| `Settings` | The configuration, theme and font metrics of the window |
| `Previews`, `Dock`, `ActivityPanel`, `ProgramNotices`, `Control`, `Feedback` | One feature each |

A method belongs to the type whose state it changes. It takes any other feature as an argument, so its signature lists everything that it can read or change. For example, `Overlay::open_palette` takes the workspace and the input state because opening the palette cancels a pending tab name and an unfinished close. Keep a method on `Desktop` when it needs four or more features.

### File previews

The client workspace owns terminal and file blocks. Each tab has one split
tree. Its leaves refer to blocks by pane ID. Moving a block changes its
position. Closing a block removes only its leaf. A file stays open when the
terminal that opened it exits.

The host saves the mixed layout and the file paths in `file_windows`. Process
commands use the terminal projection. Each client loads file contents from
the host through the preview reader. A preview dialog has a separate
selection until you open it in a pane. Text, images, PDFs, and animations
use the same file viewer.

### Desktop commands

Key bindings, menu items, and palette rows use `Command`.
`Dispatch::resolve` checks the command and selects its target. Both
`Desktop::can_run` and `Desktop::try_run` use this resolver. A check reads
the desktop and returns the admission result. Each resolver branch selects
an input policy. On execution, `Dispatch::apply` applies that policy and
then runs the command effect in the same GPUI update. Window commands keep
workspace focus. The client catalog checks each host edit before it sends
the request.

A cached view can select an attached tab. Host mutations still require a live
catalog. Closing a file pane changes the local view. Remote client calls apply
their access checks before resolution.

## Connection topology

The desktop uses a local socket or connects to a host over Iroh. The transport reads the private device key and authenticates the peer. It uses the same network settings to open the listener and to create an invitation. A direct-only or private relay address stays private when the client saves it.

The server grants access through SSH or an invitation. A public key identifies a host. It does not grant access. The server checks the device grant on connection and before it opens each service stream. The client distinguishes a lost connection from revoked access. All windows on a host share a catalog. Each terminal attachment has its own generation and pending input. See [remote access](remote-access.md) and [recovery](../concepts/recovery.md).

The client opens a fresh stream for each workspace command, catalog subscription or terminal attachment. An unread terminal stream does not block a control request. Input and output for one terminal share an ordered duplex stream. The host budgets queued PTY input and terminal replies separately. On Unix a cancellation socket wakes the reader and writer even when the PTY is full.

### Connection attempts

The desktop admits up to 12 terminal and metadata handshakes at once.
Each host can use four terminal slots and two metadata slots.
Automatic work leaves two slots available across the desktop and one slot for each service on each host.
User actions go first, followed by view recovery and then scheduled retries.
After 12 admissions, older requests go first when a slot is available.
When a viewer attaches over Iroh or a Unix socket, it has 20 seconds to confirm the process and receive the first terminal record.
Live streams and retry delays do not occupy slots. A quiet shell can stay open without a time limit.

## Shared selection

A host window appears as a tab on the desktop. Each session has one active window when it has any windows. Each window stores the focused block and, if zoom is active, the same block as the zoom target. The host selects the most recently used visible item when the active item closes. A restart restores the current selection and clears the visit history. If no visited window survives, the host prefers the next window, then the previous one. For a block, the host prefers the previous position in the layout, then the next. Only a placed block can receive focus.

The session engine checks a window edit against its live structure. Each view tracks its pending edits by window ID, including when a window moves to another session. The host run shares one order for terminal input and window edits. Each desktop follows selection in the session it displays. A change to a different session can arrive in the background. Selection does not give a client control of terminal input.

## Saved state

The host saves one ordered list of tabs per workspace. Each entry contains its ID, layout, floating groups and session membership. The snapshot also includes local tunnel IDs, sessions and endpoints. On startup the host validates the entire snapshot before it starts processes. An unsupported format stops recovery.

If a saved listener port is busy, the host restores the rest of the workspace. The listener keeps its ID and endpoint. An attempt to accept a connection reports the bind error. The host tries the same port on the next start. See [Restore a workspace](../how-to/restore.md).

The client caches the last confirmed catalog and its view preferences. It cannot restore a layout over a newer host revision.

## Crates

A part of Kade gets its own crate if it keeps a large dependency out of other code, holds checked rules, or serves several programs. Otherwise it is a module.

| Crate | Owns |
|---|---|
| `session` | Block, window and session IDs, display names, terminal ownership, selection, Undo order and layout. No I/O. |
| `protocol` | Messages and framing, including the private restart and terminal control requests. |
| `transport` | Local workspace sockets on Linux and macOS. The `iroh` feature owns device keys, addresses, route discovery and remote streams. It does not decide who may connect. |
| `paths` | Per-user file locations, private files, locks and directory access. |
| `release` | Verify the distributor's signed release record and the selected package. The desktop and SSH installer use the same verification rules. |
| `server` | Run processes and terminals, save workspace state, publish services and check device access on each connection and stream. |
| `client` | Connect to local and remote hosts, pair devices, check for server updates, and follow the catalog. Attach terminals, transfer files and forward connections. Track pending layout and pane name changes for the original host run. |
| `terminal` | Run Ghostty for the host and client. Export screens, encode input and restore scrollback. Only this crate calls Ghostty directly. A terminal-only build uses typed settings without loading Lua. |
| `preview` | File content decoding, syntax highlighting and image conversion. |
| `config` | Key definitions, command IDs and colors. Enable the `lua` feature to read configuration files, bind shortcuts and run callbacks. |
| `kade-cli` | The CLI, Lua scripts and the workspace server entry point. Linux and macOS also support the network publisher. |
| `kade-desktop` | The GPUI application, including controls, terminal painting and bundled assets. It starts the matching CLI with `host --desktop` when this computer needs a server. |
| `kade-mobile` | The iPhone and Android entry points for the same GPUI workspace. |

| Change | Owner | Boundary |
|---|---|---|
| Select a tab or resize the sidebar | `sidebar.rs` | The sidebar controls reveal, swipe state and saved width. The window passes pointer events and bounds. |
| Place Find | `workspace/grid/find.rs` | Choose the header or floating layer once. Both use the same control. |
| Follow a host | `client/src/hub.rs` and `client/src/host.rs` | The hub keeps one server engine per host identity. That engine owns the feed and rejects events from retired connections. |
| Follow a session | `client/src/session/engine.rs` and `client/src/block/tracker.rs` | A revision includes the session, its windows and all its blocks, including services and detached terminals. |
| Open block content | `client/src/session/engine/content.rs` | Each view reports its visible tiles. The session engine keeps one attachment per process in each view. The view can retain up to four recent terminals. A hidden view clears its demand. |
| Submit a window edit | `client/src/workspace/edits.rs` | Check the session and reserve a turn on this host run. The view owns its pending edits. |
| Settle a pending edit | `client/src/session/structure/tracker.rs` | Match the reply and catalog revision even if the window changed sessions. |
| Follow a pane after a move | `client/src/workspace/movement.rs` | Wait for the live catalog to show the same process at the destination. Cancel the move if the process exits. |
| Transfer a window | `server/src/session/selection.rs` | Move the window, live blocks and panes held for Undo together. Keep the global order. |
| Create a session with windows | `server/src/session/creation.rs` | Reserve all initial tabs and panes together. Keep each launch with its process until the host commits the layout. |
| Start a terminal | `server/src/session/launch.rs` and `server/src/session/launch/plan.rs` | Bind the pane to its destination. Start the process outside the writer lock and check the destination again. |
| Retry a launch | `server/src/session/store/starts.rs` | Check the caller and arguments. A duplicate request waits for the first attempt. Each operation has a separate history. |
| Commit a host edit | `server/src/session/store/edit.rs` and `server/src/session/store.rs` | Assign one revision to the draft. Publish the draft and its receipts only after any required save succeeds. |
| Stop the host for an update | `server/src/lifecycle/update.rs` and `server/src/session/store/recovery.rs` | If the writer or storage is busy, refuse the stop. A later attempt needs a new request. |
| Expire an Undo reservation | `server/src/session/store/waiters.rs` | Wait for the next deadline or a change to the published state. The connection listener can accept requests during a save. |
| Retry a group close or Undo | `server/src/session/close_replay.rs` | Check the caller, close ID and original selection. Session Undo also matches the catalog version of the close. A retained result returns without a second edit. |
| Call a service | `server/src/blocks/provider.rs` | The registry controls the service lifetime. A call uses the endpoint and checks the caller's access. |
| Apply a host layout | `workspace/hosted_tabs.rs` and `layout.rs` | Skip a pending edit during refresh. Check the pane names, split tree and floating groups before attaching any terminal. |
| Select a release | `release/src/feed.rs` and `release/src/artifact.rs` | Check the channel, platform and release number before the caller can use a downloaded file. |
| Copy a batch | `cli/src/copy/route.rs`, `client/src/files/native.rs` and `paths/src/transfer/merge.rs` | The CLI and Lua share one route. The receiver checks all staged entries before it changes the destination. |
| Edit a split tree, floating group or pane placement | `session/src/layout/` | Hosts and clients call the same functions on pane indexes. A rejected edit leaves the layout unchanged. |
| Offer Undo | `client/src/workspace/close.rs` and `client/src/workspace/undo.rs` | All views of one server run share close history. The client waits for the restored process before it releases input. |
| Save a client checkpoint | `client/src/hub/checkpoint.rs` | Write the latest confirmed structure and view preferences for the host. Finish the last write at shutdown. |
| Resolve a shortcut | `config/src/shortcuts.rs` | Keep the matched prefix and its deadline together. Try a failed continuation once as a new shortcut. |
| End a pane gesture | `workspace/drag.rs` | One variant holds the data needed to complete or cancel the gesture. |
| Display a message or track a download | `components/feedback.rs` | Replacing the message cancels its timer. Each save has one completion. |
| Refresh a file | `server/src/file_watch.rs`, `client/src/host/watch.rs` | Share native directory watches. Each host connection uses one private workspace stream for paths. Read after registration and after each change. Keep file events out of the catalog. |
| Change the current preview | `preview/src/navigation.rs` | Validate the step before loading. Accept a completion only for the current selection. |
| Accept catalog callbacks | `protocol/src/connection.rs`, `client/src/link.rs` | The link owns one lease. The transport sends a weak connection token with each callback. A foreign endpoint cannot replace the lease. |
| Apply PTY changes | `terminal/src/engine.rs`, `server/src/blocks/terminal.rs` | The server owns the engine. It drains replies from each output record and completed resize before applying the next record. |
| Give a client control of a pane | `session/src/terminal/control.rs`, `server/src/blocks/terminal/control.rs` | The first file decides who owns the pane. The second matches streams to clients. |
| Record an exit or the end of output | `session/src/lifecycle.rs` | The server cannot set a phase directly. Closing the PTY early would hang up a process that only closed its output. |
| Track terminal changes | `session/src/terminal/cursor.rs` | Each shell has a stream ID. Output, synchronized output timeouts and successful resizes advance its cursor. The host retains the replay window. |
| Restore closed work | `session/src/undo.rs` and `server/src/session/undo/` | The model computes the position. The host checks the reservation, resources and saved state. |
| Restore a viewer | `client/src/terminal/viewer.rs` and `client/src/terminal.rs` | The replica requests the same pane on reconnect. The desktop binds the pane to a host. Queued input expires when the connection changes. |
| Encode terminal frames | `protocol/src/terminal/` | Convert between wire fields and session values. Reject live updates before the first screen on a resumable stream. |
| Choose a terminal size | `session/src/ownership.rs`, `server/src/blocks/terminal/sizing.rs` | The host tracks size claims by attachment. The desktop and interactive CLI ask it to follow input focus. A separate size owner keeps its claim across focus changes. |
| Resize a terminal | `protocol/src/terminal/grid_size.rs` | Name rows and columns. Convert to wire, PTY and emulator order at each adapter. |

The host ends a synchronized output hold after one second, even without a viewer. It sends an empty output frame so the timeout advances the replay cursor without inserting bytes into a partial escape sequence. A new viewer receives the released screen. The desktop keeps its own timeout in case the connection stalls.

Desktop paths in this table start at `crates/desktop/src/`. Other paths start at
`crates/`. See [Code style and review](development/code-style.md) before changing the
boundary. Check [the dependency rules](development/verification.md#source-boundaries)
afterward.
