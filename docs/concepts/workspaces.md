# Sessions, tabs and panes

Suppose you have a website and a blog on the same server.
You can give each project its own session and keep the logs next to the shell you use for deployment.

```text
Server
├── Website
│   ├── Deployment
│   │   ├── Shell
│   │   └── Logs
│   └── Tests
│       └── Shell
└── Blog
    └── Drafts
        └── Shell
```

In this example, **Website** is a session, **Deployment** is a tab and **Shell** and **Logs** are panes in that tab.

## What happens if you open the same tab on two computers?

The host keeps one active tab per session. It also remembers the focused pane and the zoom setting for each tab.
If both computers show **Website** and you zoom **Logs** on your laptop, your workstation shows **Logs** too.
A computer that shows **Blog** stays in that session.

Selecting a pane does not take control of its terminal.
Each computer can scroll through the output independently.

If you move the divider, both computers get the new layout.
The host saves the split as a ratio so it also works on a smaller screen.
The exact number of columns depends on the window and font size.

## What happens when you close a pane, tab, or session?

The host keeps the shells and their jobs running during the [Undo period](../reference/session-restore.md#set-the-undo-period).
If you undo the close, you return to the same shells.

When the period ends, a Unix host sends a hangup signal to each closed terminal's process group.
The shell can save its history and notify its jobs.
The host then stops any processes that remain in that group.
Programs that started a separate Unix session can continue to run.

## What happens when you detach a terminal?

A detached terminal keeps running outside the tab. You can still attach to it.
To focus it in the desktop, first place it in a tab in the same session.
Other detached terminals keep running.

## What happens if you open a second window?

Windows in one desktop app share the session list and program activity for each host.
You can keep a different session open in each window. Windows that follow the same session share its active tab.
You can close the first window and keep working in the second one.

## Which terminals stay connected?

A window opens the terminals it shows. It keeps up to four recent panes ready for a quick tab switch.
When you switch hosts, the window releases all terminal views on the previous host.
The host keeps the shells running. The sidebar still receives session and activity updates.
When you return, Kade checks the terminal identity before it sends input.

## Who controls a pane?

A program needs one terminal width to know where to wrap a line.
The computer with control sets that width and sends keystrokes.
Both computers can read the output.

If neither computer has control, the host uses the size of the first view that's ready.
A temporary disconnect preserves your control unless another computer takes it.

See [Connect another desktop](../how-to/connect.md#return-to-the-host) to transfer control.
