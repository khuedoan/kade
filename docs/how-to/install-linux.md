# Install Kade on Linux

Use a checkout of Kade with Nix and flakes enabled.
You can run the host on a machine without a display. The desktop requires Wayland.

## Start a host

From the repository root, build the CLI and start the host in the foreground.

```sh
nix build .#cli -o result-cli
./result-cli/bin/kade --version
./result-cli/bin/kade host
```

Keep this terminal open. In a second shell under the same account, run
`./result-cli/bin/kade terminals`. An empty list is valid before you open a shell.

## Open the desktop

From the same checkout in a Wayland session, run `nix run .#desktop -- --local`.
Open a tab and repeat the list command. The new shell should appear.

For [SSH setup](../reference/host-setup.md#start-a-workspace-from-ssh), install the CLI on the host
with `nix profile install .#cli`. Check that `ssh user@host kade --version` works from the client.
For a persistent service on NixOS, see [Linux accounts](linux-accounts.md).
