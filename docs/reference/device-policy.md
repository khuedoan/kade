# Device policy

Use a device policy to restrict remote access for all accounts on one computer.
Run `kade server device-policy` to check the effective rules. Add `--json` for scripts.
This check does not start a server.

## Settings

A policy is a JSON object. Omitted permissions are allowed by policy. A policy cannot grant a device access to a workspace.
If two sources set different values, `false` takes precedence.

```json
{
    "managed_by": "Example Operations",
    "allow_pairing": false,
    "allow_public_discovery": false
}
```

| Key | Effect when set to `false` |
| --- | --- |
| `allow_remote_access` | Block outgoing Kade connections, remote publication, setup over SSH, pairing and public discovery. Local workspace sockets stay available. |
| `allow_pairing` | Refuse new SSH grants and invitations. Previously authorized devices can still connect. |
| `allow_public_discovery` | Disable publication and lookup through public address discovery. Use a direct address or a private relay. |

The optional `managed_by` string identifies the administrator in refusals.
It can contain up to 128 bytes and no control characters.
For a local-only computer, set `"allow_remote_access": false`.

The policy restricts Kade’s own connections. Programs that run inside a shell keep their normal operating-system permissions.

## Locations

| Platform | Administrator setting |
| --- | --- |
| Linux | `/etc/kade/device-policy.json` |
| macOS | `/Library/Application Support/Kade/device-policy.json`, or a forced `KadeDevicePolicy` string in the `dev.kade` domain |

On Unix, root must own the file and its directory. Give them modes `0644` and `0755`, respectively. Neither can be a symbolic link. Kade does not read a policy from the user’s configuration directory.

Each source can contain up to 16 KiB of UTF-8 JSON. A malformed or unreadable source, a duplicate or unknown field, or unsafe permissions block remote operations. Correct the source and run the check again.

## Apply changes

The desktop reads the policy at startup. Restart it to refresh menus, shortcuts and the list of machines to reopen. If pairing is disabled, enter the public key or private address of a machine that already trusts this device. You can still forget saved machines and revoke device access.

Kade checks the policy when a publisher starts, on new connections and before it grants access. Restart the publisher after a change to stop existing connections and refresh advertised services. You can leave the workspace and terminal processes running.
