# Device access

An authorized device can read terminal output and run commands as the host account.
A public host key is sufficient to identify the destination. The publisher also checks the connecting device.

| Access source | Where to remove access |
| --- | --- |
| Saved invitation or SSH pairing | On the host, use `kade peer devices` and `kade peer revoke DEVICE_ID` with the publisher's identity. |
| `--allow DEVICE_ID` | Restart the publisher without that argument. |
| NixOS account list | Change the [account configuration](../how-to/linux-accounts.md) and apply it. |
| SSH login | Remove access to the SSH account if the device must no longer be able to pair again. |

Remove every applicable grant. Removing a saved machine from a client only changes that client's list.
A publisher started with `--paired` follows the saved grants. Revoking a device leaves the shells running.

## Other permissions

The [desktop control](desktop-control.md) setting lets a trusted workspace send prompts or actions to a desktop.
Check it separately from the publisher grants. A client name selects the target desktop.
A terminal's input controller determines which attachment can type at that moment.

Use a [device policy](device-policy.md) to restrict remote access across all accounts. Manage [network routes](host-setup.md#connect-over-iroh),
forwarding options and account membership on each host.
