# Automate a workspace with Lua

Run `kade lua SCRIPT [ARG...]` on the workspace host. Use `-` for standard input or `-e CODE` for inline Lua 5.4 code.

Kade runs each script in a separate [Lua 5.4](https://www.lua.org/manual/5.4/) state with file and process access under your user account. Only run scripts you trust. Supply source code. Kade rejects compiled chunks as script input. The [configuration limits](configuration.md#lua-environment) apply only to `config.lua`.

The script connects to the local workspace selected by `KADE_SOCKET`. Use `kade.args` for script arguments, `kade.cwd` for the working directory, and `kade.whoami().block` for the current block ID, when available.

## Run a job in a session

Use `kade.run(options)` to start a job without waiting for exit. Set `session` to a session name or ID to open a new window in that session. Omit `session` to start the job outside a window.

Run this script with a command as its first argument. Add the command's arguments after it.

```lua
local job = kade.run { argv = kade.args, session = "Build" }
local code, reason = job:wait(30000)
if not code then error(reason) end
io.write(job:output())
os.exit(code)
```

Set `cwd` to an absolute directory or omit it to use the script's working directory. The other options are `env`, `label`, `focus`, and `keep_open`. The host runs the argument array directly. [Job options](cli.md#start-a-block-or-job)

- `job:status()` returns `"running"` or `"exited"`. A second value gives the exit code after exit.
- `job:wait()` waits for an exit code. Pass a time limit in milliseconds to return `nil, "timeout"` when the limit expires.
- `job:output()` captures the terminal text. Output can still arrive after exit if a background process has the terminal open.
- `job.block` is a block handle. `job.window` is a window handle for a job that starts in a session.

Jobs keep running when the script exits or its wait times out. The host retains the last 32 completed jobs until restart. [Job completion and capture](cli.md#wait-for-a-block-window-or-session)

## Handle events and timers

Use `kade.on(kind, callback)` to handle workspace events. Use `"*"` to handle every event in the workspace stream. Kade opens the stream when you register the first handler. [Workspace event names and fields](cli.md#subscribe-to-events-from-lua)

```lua
local handler
handler = kade.on("child_exit", function(event)
    print(event.pane, event.code)
    kade.cancel(handler)
    kade.stop()
end)
kade.after(10000, function()
    print("No child exited within 10 seconds")
    kade.stop()
end)
```

Use `kade.after(milliseconds, callback)` for one call. Use `kade.every(milliseconds, callback)` for repeated calls. A repeated timer starts its next interval when its callback returns. Each time interval is 1 to 86,400,000 milliseconds.

Each registration returns an ID. Pass it to `kade.cancel(id)` to remove that registration. One script can have up to 64 active registrations.

Kade calls one callback at a time after the script's main chunk returns. The script exits when its last registration ends or after a callback calls `kade.stop()`. Handler and timer registrations last for one running script process. A callback error or an event stream error ends the script.

Use `kade.ui.input`, `kade.ui.confirm`, `kade.ui.choose`, or `kade.ui.pick` in the main chunk or in a callback. The active callback waits for a reply before Kade calls the next callback. [Ask a question from a host script](desktop-control.md#ask-a-question-from-a-host-script)

## Use handles for blocks, windows and sessions

Use `kade.block(selector)` to look up a terminal once. The handle stores the persistent ID in `block.id`, the terminal handle in `block.name` and the original process address in `block.process`. Use `block:matches(event.process)` to compare the boot, block and process IDs.

Send input with `block:send(text)` or read output with `block:capture()`. These methods stay bound to the original process. They cannot send input to a replacement shell that uses the same name.

Use `kade.session(name_or_id)` to find an open session. Read `session.id` or use `session:run(options)` to start a job in that session. Omit the `session` option when you run a job by this method.

Read `window.id` to get a window's ID. Use `window:snapshot()` to read its current workspace record.

## Arrange existing blocks in a window

Pass a window name and a layout to `kade.adopt_layout(name, layout)`. Each leaf is a live block ID or block handle. Each split has an `axis`, `first` and `second` children, and an optional `ratio` for the first child. Use `x` for a side-by-side split or `y` for a stacked split. Use a ratio from 0.1 to 0.9. The default is 0.5.

```lua
local window = kade.adopt_layout("Development", {
    axis = "x",
    ratio = 0.6,
    first = kade.block(kade.args[1]),
    second = { axis = "y", first = kade.args[2], second = kade.args[3] },
})
print(window.id)
```

The host adopts the live blocks in one request and returns a window handle. Use distinct detached blocks. If the same blocks already belong to one window, the host returns that window with its saved layout. The host reports an error for a partial overlap.

## Use the workspace protocol directly

Use `kade.catalog()` for a snapshot or `kade.events()` for an iterator over snapshots. Use `kade.subscribe()` for a blocking iterator over individual events. Pass `{ ports = block }` to include port changes for a block handle or a terminal name. The host resolves a name once, when you subscribe. [Port subscriptions](cli.md#find-a-development-server)

Pass a workspace command table to `kade.request(command)`. It returns a table with `records`, raw `output`, and `code`. For `terminal.run` and `window.launch`, generate a fresh `request_id` with `kade.request_id()`. The higher-level `kade.run` function does this for you. [Workspace API](api.md)

## Copy files

`kade.cp(source, destination, options)` uses the paths and permissions of
[`kade cp`](remote-access.md#copy-files-between-machines). Give one source path
or an array of up to 1,024 paths on the same machine. The result is an array of saved paths in source order.
Use a leading `:` for the selected remote host or `HOST:` to specify a host.

Use `replace = true` to replace regular files at a named destination.
Use `preserve_mode = true` to keep ordinary Unix permissions on regular files
and on copied directories in downloads and named uploads.
Use `no_target_directory = true` to give one copy an exact destination path.
Use `refresh = true` with `recursive = true` to update differing files and
preserved modes. Refresh keeps unrelated entries.
Use `literal = true` to read a remote path that contains wildcard characters.
Use `wildcard = true` to expand brackets even when the exact name exists.

```lua
local paths = kade.cp({ "README.md", "src" }, "studio:", {
    recursive = true,
    progress = function(index, done, total)
        print(index, done, total)
    end,
})
kade.cp("studio:" .. paths[1], "README.copy.md")
```

Set `block` to a filesystem block ID to read regular files under its root.
Use relative source paths and a local destination. A source with no host
prefix uses the script's workspace.

```lua
kade.cp("src/main.rs", "main.copy.rs", { block = id })
```

The optional progress function gets the one-based item number, bytes copied
and total bytes for that item. Return `false` to cancel. A callback error also
stops the copy. Kade checks the whole batch before publication. A cancellation
before publication leaves the destination entries as they were.
