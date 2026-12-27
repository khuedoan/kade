# Connect another desktop

To use a Linux or macOS workstation from your laptop, add it with an invite code or SSH.
Use the sidebar menu or the command palette. To open the palette, press **Cmd+Shift+P** on macOS or **Alt+P** on Linux.

## On the workstation

Choose **Share this machine**. A paired device can view and control the Kade terminals on this machine, including shells that are already running.
Choose **Copy code** and send the code to your laptop through a private channel.
The QR code contains the same invitation.

Anyone with the code can open shells on this account. The code works once and expires after five minutes.
Create a new code to cancel the previous one.

## On the laptop

Choose **Add a machine** → **Invite code**. Select the camera icon to scan the QR code. Kade connects as soon as it reads a valid invitation.
If you paste the code instead, select **Connect** or press **Enter**.

The camera reads the code on your laptop. Scanning stops when Kade reads an invitation, you leave the window, you close the panel, or you switch tabs.
On Linux, Kade uses FFmpeg and `/dev/video0`. On macOS, allow camera access when the app asks. If the permission dialog stops the scan, select the camera icon again.

If you have SSH access to the [workstation](../reference/host-setup.md#start-a-workspace-from-ssh), you can skip the invitation.
Choose **Add a machine** → **SSH**. Enter your SSH destination and press **Enter**.
Kade closes SSH after setup and connects over Iroh.

## Return to the host

In the command palette, choose **Manage machines**. In **Saved machines**, search by host name or public ID. Select a machine to connect.
Select **Disconnect** to close its connection. To remove a saved machine, select **…** and check which devices the change affects before you confirm.

If another desktop controls the pane, choose **Request pane control**. On the first desktop, choose **Release pane control**.

## Check that the shell stays open

In a remote shell that supports `$$`, run `echo $$` to get the process ID.
Close the Kade window on your laptop.
Open Kade again and select the same host and pane under **Manage machines**.
Run `echo $$` again. You should see the same number.

## Revoke access

On the workstation, choose **Manage machines** → **Paired devices**. Compare the key with `kade peer id` on the laptop. Select the key and confirm **Revoke access**. Forgetting a saved address leaves the device authorized.

See [publisher options](../reference/remote-access.md#pair-a-device-with-owner-approval) for pending requests and expired invitations.
