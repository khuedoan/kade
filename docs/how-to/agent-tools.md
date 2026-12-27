# Give an agent local documentation

Use the book and CLI from the same checkout as the workspace.
Kade does not provide a hosted documentation server for the Model Context Protocol (MCP).

1. Give the agent read access to `docs/`. Start with [the CLI guide](use-cli.md).
2. To find a topic, search the Markdown files from the repository root.
3. For a workspace operation, check the request schema before you grant permission to run commands.

```sh
rg -n 'window.launch' docs/reference
kade api methods
kade api schema window.launch
```

These commands inspect the files and the CLI's method definitions.
`kade api request` sends a command to a live host and can change the workspace.
Keep private keys and workspace sockets outside the agent's reach if it only needs documentation.

For an agent that needs to use Kade, review the [skill installation steps](agents.md).
