# Run a check from a shell script

Run the script on the workspace host. It saves the job handle, waits for the result,
prints the terminal output and returns the job's exit status.

```sh
#!/bin/sh
set -eu

job=$(kade run -- sh -c 'printf "check finished\n"; exit 7')
status=0
kade wait "$job" || status=$?
kade capture "$job"
exit "$status"
```

1. Save the script as `check.sh`.
2. Run `sh check.sh`.
3. Run `echo "$?"` immediately afterward. You should see `7`.
4. Replace `sh -c 'printf "check finished\n"; exit 7'` with your check, such as `cargo test`.

Use `kade run --wait -- cargo test` when you only need the exit status.
Capture output promptly. The host retains a limited number of completed jobs.
A descendant that keeps the terminal open can still produce output after the child exits.

## Find a target

Use `kade block list` to see the terminal name, block ID, session and tab.
Use `kade window list` to find a tab ID for a [split or move](../reference/workspace-commands.md).
A display label can match more than one item. Use the ID for the operation.

If a terminal may exit and be replaced between commands, use
[a Lua block handle](../reference/host-lua.md#use-handles-for-blocks-windows-and-sessions).
