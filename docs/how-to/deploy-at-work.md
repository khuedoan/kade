# Review Kade for a team

Run a trial with two test accounts and no production credentials.

1. Decide which accounts can share shells. Use [separate workspaces](linux-accounts.md)
   for users who need separate permissions. Record who can change the service configuration.
2. Review [stored data and discovery](../reference/privacy.md). If policy excludes public lookup,
   start the publisher with an approved private route. Test a new client with that route.
3. Pair one test device. Use a second device with the host public key alone.
   Verify that only the paired device can read a terminal.
4. Check the publisher arguments for forwarding and SSH agent access. Enable only the required services.
   Review [desktop control](../reference/desktop-control.md) on each client.
5. [Remove the grant](../reference/device-access.md). Check that the connection closes and that
   the device cannot reconnect. Review SSH login rights separately.
6. [Update the test host](upgrade.md). Record which programs restart, which files persist
   and who can restore a backup.

Kade has no central policy console. Assign an owner for device removal, updates and recovery on each host.
If your organization requires a specific transport standard, review [Connection security](../reference/connection-security.md).
