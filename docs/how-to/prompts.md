# Ask for a choice in the desktop

For a shortcut on your computer, add arguments to a configuration action.
For a program on another host, use the [host prompt API](../reference/desktop-control.md#ask-a-question-from-a-host-script).
The host receives your answer. Do not enter secrets in a prompt.

## Add a choice to a local action

Merge this action into `config.lua`.

```lua
return {
    actions = {
        ["Choose a check"] = {
            args = {
                check = {
                    type = "string",
                    prompt = "Choose a check",
                    choices = { "cargo check", "cargo test" },
                },
            },
            run = function(ctx)
                return { send = ctx.args.check }
            end,
        },
    },
}
```

1. Run `kade-desktop config check`.
2. Open the command palette at an empty shell prompt. Select **Choose a check**.
3. Type **test** to filter the list. Press **Enter** to select **cargo test**.
4. Review the command. Press **Enter** to run it or **Ctrl+C** to discard it.

Press **Esc** in the picker to leave the prompt unchanged.
For several choices, see [argument types and confirmations](../reference/configuration.md#ask-for-input-in-a-desktop-action).

## Ask from a host

On the desktop, authorize only a host you trust for [desktop control](../reference/desktop-control.md).
Select that host and close the palette. On the host, run this script.

```sh
kade lua -e 'local value, reason = kade.ui.choose("Build target", {"Linux", "macOS"}); print(value or reason)'
```

If several desktops receive the question, the first reply or cancellation closes the other copies.
Check `kade client list` if no desktop responds.
For controls that remain visible, use a [panel](../reference/configuration.md#build-a-panel).
