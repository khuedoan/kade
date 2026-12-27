# Connection security

Kade uses Iroh for network connections. The host key identifies the destination.
The publisher checks the connecting device against its [grants](device-access.md)
before it gives the device workspace access.

| Step | What to check |
| --- | --- |
| SSH setup | Verify the SSH host key and account. The setup grants the device persistent access. Later workspace connections use Iroh. |
| Invitation | Protect the single-use code. For owner confirmation, compare the codes on both devices before acceptance. |
| Reconnection | Verify the saved host identity. For private routes, retain the explicit address. |
| Device removal | Revoke the grant and close any other route that can grant access again. |

## Post-quantum requirements

Kade has no setting to require post-quantum key exchange or to report compliance with a post-quantum policy.
SSH setup and the subsequent Iroh connection have separate transport settings.
A policy on the SSH client alone cannot enforce a requirement on the workspace connection.

For a deployment review, record the Kade revision and the Iroh and TLS versions in `Cargo.lock`.
Check the actual platform build and your organization's requirements before approval.
[Discovery settings](host-setup.md#discovery-and-privacy) control how a device finds a host.
