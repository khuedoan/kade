# Return to a remote shell

You need a Linux workstation running Kade and a second computer with Kade Desktop.
You will start a shell on the workstation, close the desktop on the second computer and reconnect to the same process.

## Add the workstation

1. On the workstation, choose **Share this machine**. Copy the invitation code.
2. On the second computer, open **Add a machine** and choose **Invite code**.
3. Paste the code and press **Enter**. If you use the camera to scan the QR code, Kade connects automatically.

The code grants shell access to your account. Use a private channel to send it. You can also [connect with SSH](../how-to/connect.md#on-the-laptop).

## Identify your shell

Select a tab on the workstation. In the shell, run these commands.

```sh
export KADE_EXAMPLE=workstation
echo "$$ $KADE_EXAMPLE"
```

Note the process ID. Leave the shell open and quit Kade Desktop on the second computer.

## Reconnect

Reopen Kade Desktop. Select the same tab and run `echo "$$ $KADE_EXAMPLE"` again. You should see the original process ID and `workstation`.

If the workstation does not reconnect, open **Manage machines** and select **Connect** beside its name.

![Manage machines shows a saved Linux workstation and the Connect action](../assets/machines.png)

If you see a different process ID, check the selected machine and tab. A [host restart](../concepts/recovery.md) can restore a layout but cannot keep the old shell process alive.
