# Give each Linux account a workspace

Use the NixOS accounts module for independent workspaces on one machine.
You need an existing Linux account for each person and administrative access to the system configuration.

1. Run `kade peer id` on each client. Verify which account each public key belongs to.
2. Import the module and set `services.kade.accounts` as shown in the
   [two-account example](../reference/remote-access.md#publish-workspaces-for-several-linux-accounts).
   Replace both example IDs. Use separate IDs to test isolation.
3. Apply your NixOS configuration. For a system with a local configuration, run `sudo nixos-rebuild switch`.
4. For the account `alice`, inspect the services and get the publisher's public key.

```sh
systemctl status kade-workspace-alice.service kade-peer-alice.service
sudo journalctl -u kade-peer-alice.service -b
```

5. On Alice's device, run `kade-desktop --iroh HOST_KEY` with Alice's host key.
   Repeat with Bob's host key. The second connection must fail if only Bob's device has that grant.

## Check account access

At startup, systemd checks the Linux account through the `kade-account` PAM service before it starts each workspace or publisher. Each process runs as that account. The service does not register a local desktop login.
The device grant authenticates the remote connection. Kade never asks for a Linux password over the network.

PAM checks apply when the unit starts. Expiring an account does not stop a running publisher. To close remote connections immediately, stop the publisher.

```sh
sudo systemctl stop kade-peer-alice.service
```

Correct any account restriction before you start the publisher again. Check the journal for `224/PAM` if a unit fails at startup.

## Revoke access

Remove a device ID from `devices` and apply the configuration. NixOS replaces the publisher and closes its connections. The workspace keeps its sessions. Check that the removed device cannot reconnect.
Set `devices = [ ];` to keep only the local workspace. Remove the account entry to stop both services.

## Restrict the computer

Use the [device policy](../reference/device-policy.md) to control all accounts, including Kade processes that users start themselves.
For example, disable invitations, SSH grants and public address discovery.

```nix
{
  services.kade.devicePolicy = {
    managedBy = "Operations";
    allowPairing = false;
    allowPublicDiscovery = false;
  };
  services.kade.accounts.alice.directOnly = true;
}
```

When public discovery is disabled, set `directOnly = true;` or set `relay` to a private relay URL for each published account. Keep the full address from the publisher log. A key alone cannot locate a private host.

Set `allowRemoteAccess = false;` to stop all managed publishers and keep local workspaces.
Run `kade server device-policy` to confirm the effective policy.
