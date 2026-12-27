# Restore an editor after a host restart

Use a foreground program rule when an editor can load its own session file.
The host reads the rule before it starts. Check the paths on the host.

## Save a Neovim session

1. In a trusted project directory, run `pwd -P` and `command -v nvim`.
   Record the absolute paths.
2. Start `nvim notes.txt`. Open the files you want to restore.
3. Run `:mksession Session.vim`. Save your edits separately.
4. Exit Neovim before you install the rule.

## Match the command

Create `~/.config/kade/resume-rules.json` on the host, or use the directory selected by `XDG_CONFIG_HOME`.
If the file exists, add the object to the existing array.
Replace both executable paths and the project path.

```json
[
    {
        "program": "/usr/bin/nvim",
        "args": ["notes.txt"],
        "cwd": "/home/alex/homelab",
        "resume": ["/usr/bin/nvim", "-S", "Session.vim"]
    }
]
```

Keep the file writable only by its owner. The editor can execute commands in the session file.
Use a directory and session file you trust.

## Check the result

1. Save work in all panes before you restart the host to load the rule.
2. In the specified directory, start `nvim notes.txt` again. Leave the editor open.
3. Stop the host cleanly. Start it again with the same account and workspace socket.
4. Check the restored files in the editor.

A signed program report takes priority. A crash does not give Kade a chance to match this rule.
If you see a shell, check the exact arguments, paths and [restart checks](../reference/session-restore.md#signed-commands-and-restart-limits).
Remove the rule before the next startup to cancel it.
