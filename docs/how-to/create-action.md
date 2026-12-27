# Insert a command with a custom action

Use a Lua action to put a command at the prompt for review.
The example inserts a Git command. It leaves the final **Enter** to you.

1. Open [config.lua](../reference/configuration.md#file-locations).
2. Add the action and its binding to the corresponding tables.

```lua
return {
    actions = {
        ["Check changes"] = function(ctx)
            if ctx.pane then
                return { send = "git status --short" }
            end
        end,
    },
    shortcuts = {
        bindings = {
            ["ctrl+b > g"] = "Check changes",
        },
    },
}
```

3. Save the file. Run `kade-desktop config check`.
4. In a terminal at an empty shell prompt, press **Ctrl+B**, then **G**.
5. Check the command before you press **Enter**. Use **Ctrl+C** to discard it.

Choose **Check changes** in the command palette to run the same action without the shortcut.
To run a built-in desktop command, return `{ command = "window.new" }` instead.
Use [action IDs](../reference/actions.md) for built-ins and the exact action name for your own functions.

To request a value, [add a prompt](prompts.md).
To run the action from a shell, see [named actions](../reference/cli.md#run-a-named-action).
