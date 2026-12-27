# Your first hosted job

Let's run a command on a [workspace host](../reference/host-setup.md) and read its output after it finishes.

On the host, run this command.

```sh
kade run -- echo "Hello from Kade"
```

You should see a pane ID instead of `Hello from Kade`.
The command ran in its own terminal.

Use the ID to wait for the command to finish and read the output.
Replace `PANE` with the same ID on both lines.

```sh
kade wait PANE
kade capture PANE
```

You should now see the message.

```text
Hello from Kade
```

You can also save the ID in a variable if you want to [automate this](../reference/cli.md#wait-for-a-block-window-or-session).

```sh
pane=$(kade run -- echo "Hello from Kade")
kade wait "$pane"
kade capture "$pane"
```
