# Update a workspace host

You can update the CLI while a protocol 23, 26, or 27 host continues to run.
Check the host with `kade server check`. The state `compatible` identifies an
older host that supports a limited command set. See [Host compatibility](../reference/api.md#host-compatibility).

Schedule the update with everyone who uses the workspace. A server restart stops the running programs,
disconnects clients and clears Undo.

For a Linux host that uses a signed channel, follow the
[signed SSH install procedure](../reference/host-setup.md#install-a-signed-release-over-ssh).
Stop the service and repeat the channel install command to apply the upgrade.

1. Save open files, finish jobs and record commands you need to run again.
2. Check `kade --version` and `kade-desktop --version`. Build or install
   [both programs](../getting-started/installation.md) from the same revision.
3. For a local server started by the desktop, open the updated app.
   Choose **Later** to finish work or **Restart** when it is safe to stop the programs.
   Kade can restart an idle server automatically. See [Update the local server](../reference/session-restore.md#update-the-local-server).
4. For a host you run yourself, stop the publisher and host on that machine.
   Start the updated host with the same account, socket and state directory.
   Start the publisher with its original identity and access rules.
5. Run `kade terminals` on the host. Reconnect a client, open a restored pane and check the directory with `pwd`.

A protocol mismatch can prevent a connection. An unsupported saved layout can prevent startup.
Keep a copy of the original state and the previous build. Kade does not migrate older layouts.
See [Session restore](../reference/session-restore.md) before you change the saved files.
