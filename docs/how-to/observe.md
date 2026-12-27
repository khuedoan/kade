# Watch a job exit in Lua

Subscribe before starting the job. A short job can finish before the next catalog snapshot arrives.

Save this file as `watch.lua` on the host.

```lua
local next_event = kade.subscribe()
local job = kade.run { argv = { "sh", "-c", "exit 7" } }

for event in next_event do
    if event.kind == "child_exit" and job.block:matches(event.process) then
        print(event.pane, event.code)
        break
    end
end
```

Run `kade lua watch.lua`. The line contains the terminal name and `7`.
A second job with another process address cannot satisfy the check.

## Stop a handler after a deadline

Use callbacks if you also need a timer. This example waits up to ten seconds for a bell.
Run it on the host. In another pane, run `printf '\a'`.

```lua
kade.on("bell", function(event)
    print(event.pane)
    kade.stop()
end)

kade.after(10000, function()
    print("No bell")
    kade.stop()
end)
```

Callbacks start after the main script returns. A blocking callback delays every other callback.
For available fields, see [workspace events](../reference/events.md).
