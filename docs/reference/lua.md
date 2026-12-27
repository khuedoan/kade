# Lua API

Use `kade lua script.lua` to run a host script. The script runs with your account's permissions.
The [configuration environment](configuration.md#lua-environment) has a separate set of functions and limits.

## Script state

| Value | Meaning |
| --- | --- |
| `kade.args` | Script arguments, starting at index 1 |
| `kade.cwd` | Working directory at startup |
| `kade.whoami()` | Host and invoking resource IDs from one revision. See [CLI selectors](cli.md#select-a-resource). |
| `kade.null` | JSON null in a Lua table |

## Jobs and handles

| Call | Result |
| --- | --- |
| `kade.run { argv = { "git", "status" } }` | Job handle with a `block` field |
| `kade.window(selector)` | Window handle with a stable `id`. Call `window:snapshot()` to get the latest layout. |
| `kade.session(name_or_id)` | Session handle for an existing session |
| `session:snapshot()` | Current session name, active window and all window and block IDs |
| `session:run(options)` | Job in the session with a window handle |
| `job:status()`, `job:wait()` | Check the job or wait for it to exit |
| `job:output()` | Read the job output |
| `kade.block(selector)` | Handle bound to the resolved process |
| `block:matches(process)` | Whether an event belongs to this process |
| `block:capture()`, `block:send(text)` | Read terminal text or send input |
| `window:snapshot()` | Read the current window state |

Keep the handle when you start a job. Resolving the same name later can select a different process.
See [Host scripts](host-lua.md) for job options and examples.

## Requests and streams

| Call | Result |
| --- | --- |
| `kade.request_id()` | A new request identifier |
| `kade.request(command)` | Reply table with `code`, `records` and raw `output` |
| `kade.catalog()` | Current workspace snapshot |
| `kade.events()` | Blocking iterator over catalog snapshots |
| `kade.subscribe()` | Blocking iterator over individual [events](events.md) |
| `kade.subscribe { ports = block }` | Also receive port changes for one terminal |

Check `code` before using reply records. Use `pcall` to catch a Lua error, for example when a handle has expired.
See the [workspace API](api.md) for request fields and retry rules.

## Callbacks

`kade.on(kind, callback)` passes one event to the callback. Use `"*"` for all events.
`kade.after(ms, callback)` runs once. `kade.every(ms, callback)` waits another interval after each call.
Use 1 to 86,400,000 milliseconds. All three functions return an ID. Keep at most 64 registrations active.
Call `kade.cancel(id)` to remove one or `kade.stop()` to stop the loop.
The loop starts when the main script returns. See [Watch a job exit](../how-to/observe.md).

## Desktop prompts

Use `kade.ui.action("pane.split right", "laptop")` to run a
[desktop action](actions.md) on a connected client. The second argument is optional
when one client is connected. Kade rejects actions that require local input.

Use `kade.ui.input` for text, `kade.ui.pick` for a selection, `kade.ui.choose` for buttons
and `kade.ui.confirm` for confirmation. Handle cancellation before you start work.
See [Desktop control](desktop-control.md) for arguments, target selection and trust settings.
