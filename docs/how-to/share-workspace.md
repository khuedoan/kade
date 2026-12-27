# Share a workspace with another device

Use this procedure when you trust another device with every shell in your workspace.
For different users, [set up separate accounts](linux-accounts.md).

1. On the client, run `kade peer id`. Compare the public ID with the device owner through a trusted channel.
2. On the Unix host, start `kade host` if the host is not already running.
3. In another terminal under the same account, run the following command.
   Replace `CLIENT_ID` with the public ID. Use this procedure on a workspace without an existing publisher.

```sh
kade peer serve --allow CLIENT_ID
```

4. Give the client the host public key from the publisher.
   On the client, run `kade-desktop --iroh HOST_KEY` with that key.
5. Open a shell on one device. Check that the other device can see the same tab.
6. Stop the publisher with **Ctrl+C** to end this grant. Leave the host running to keep the shells.

To retain access after the publisher exits, use [pairing with a confirmation code](../reference/remote-access.md#pair-a-device-with-owner-approval).
For a private network, review [discovery](../reference/privacy.md) before you start the publisher.
