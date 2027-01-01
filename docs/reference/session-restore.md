# Session restore

A client can close while its terminals continue to run. When a live stream drops, Kade can request the missing terminal frames. The host sends the current terminal snapshot if the frame history has expired.

If Kade cannot confirm a write, it pauses further typing in that pane. Check the prompt after you reconnect. Press **Ctrl+C** to cancel a partial command or **Esc** to continue typing. Kade does not resend the interrupted input. A completed write alone cannot tell you whether the remote program ran a command.

On a standard host restart, Kade opens its saved panes in their previous order. It restores pane names, block IDs, and tab membership. When the desktop reconnects, it selects the previous tab and pane if the host restored them.

If Kade cannot enter a saved pane's directory, it opens the pane in the default directory. Kade uses `terminal.initial_directory` if it can enter that directory. The host log records the block ID and the error category. A new launch with an explicit `--cwd` still requires access to that directory.

With session restore on, the host saves a new interactive shell or a new command pane in a tab before it publishes the change. If the save fails, the host stops the new process. Existing tabs and focus stay the same. You can retry the request after you correct the storage problem.

A saved command pane opens with a fresh shell. This applies while the pane is open, including when `--keep-open` displays the final screen. The host discards the command, its launch environment, its input, and its output. Detached command jobs expire on restart.

The host checks the working directory of each saved pane once a second. It saves a change even if you do not edit the layout. A clean shutdown saves the directory again if it is available. If the host crashes before the next successful save, the shell can reopen in the previous directory.

The host saves each tab’s split sizes and floating pane positions. Open the tab with **Switch tab** on any connected device. The host removes exited panes. If the save after a pane exits fails, the host keeps the last saved layout and records the error category in the host log. Devices that show the same session follow its active tab, focused pane and zoom. Terminal input control stays with the device that holds it.

Kade uses workspace format version 9 while file panes are open. The host saves their block IDs, paths and positions. Each client reads the current files from the host. Close all file panes before you switch to an older host. Workspaces without file panes use version 7. A command pane uses the same shell record as an interactive pane. Tab layouts and program restart records use block IDs. A detached interactive shell keeps its session without a tab. A restored shell keeps its block ID and starts a new process.

The host saves local TCP listener and dial blocks in a separate table in the same transaction. A previous host that reads version 7 can open the layout and change it. It leaves the tunnels inactive. When you return to the current host, it restores the tunnels for sessions that still exist. A new session with the same name cannot take over a deleted session's tunnels.

A listener that cannot bind its saved loopback port stays unavailable. The
host logs the error and continues to restore the workspace. An unavailable
listener keeps its ID, session, and port in the saved workspace. You can
inspect, assign, or remove the listener. Session close hides it until you
select Undo. The Undo deadline removes it. Kade reserves the port while it
keeps the listener. The host tries to bind the same port at the next restart.

Kade can read a version 8 layout with embedded tunnels. The next save moves the tunnels to the separate table. The host rejects other layout versions. After a restart, recreate filesystem and executable provider blocks and any blocks that a remote device opened.

If the host cannot read or restore its saved layout, it stops and keeps the saved layout for the next start. Check the host log and correct the cause. To start a temporary workspace without changing that layout, set `KADE_RESUME=0` for that run. A saved program command is single use, even if a later step of the restore fails.

Desktop format version 12 stores the last confirmed host catalog, the selected tab ID, mute and unread flags, and view preferences. Kade uses this copy while it reconnects. A fresh catalog replaces the saved copy. The desktop never submits the copy as a layout edit.

Only one desktop window can save to the same layout file at a time. A window that cannot lock the file shows a notice and leaves the file unchanged. If the file is damaged or has another format version, the window that holds the lock renames it to end in `.unreadable` and saves a new one. The server still has your tabs and shells.

## Update the local server

Kade Desktop checks the local server when it opens this machine at startup. If the builds differ, Kade can restart an idle server automatically. It asks first if a client is connected or the server still has sessions, shells, jobs, or items you can undo.

Choose **Later** to keep the server and its programs running. Kade checks again the next time you open the app. If the protocols differ, the desktop cannot connect until you restart the server.

Save your work before you choose **Restart**. This stops programs in local terminals, disconnects other clients and clears Undo. With session restore enabled, the new server opens the saved layout with new shells.

This check applies only to servers that Kade Desktop started with update support. Manage remote servers and servers you started yourself on their host.

## Close and restore a session

Select a [session](desktop.md#tabs-and-sessions). In the command palette, choose **Close session**. The session and its tabs disappear from all connected devices. By default, the host keeps the shells running for 60 seconds.

Select **Undo** or choose **Undo close** before the period ends. Kade restores the session, tab order, split layouts, and live shells. It returns to the previous pane if that pane is still running.

Kade keeps the current tab visible until each restored pane has a screen. You can type while you wait. When the tab opens, Kade sends the keys to the original pane. If you switch panes, Kade discards the pending input. The same input rules apply while the host creates a session.

When you close a pane or tab, Kade holds your input until the host confirms the close. Only the expected shell in the same session can receive the keys. If you change focus, Kade discards the pending input. If another shell takes its place, Kade discards the keys. It pauses input in that shell if it is visible.

Kade can hold up to 512 key events while it waits. A key press and release count as two events.
After 256 events, only key events can enter the queue. If the queue overflows, Kade discards the pending sequence and pauses input.
Press **Esc** to resume or **Ctrl+C** to cancel the command.

You can also use the session name or ID on the host.

```sh
kade session close Work
kade session undo Work
```

Kade retries one interrupted session close or targeted Undo on the same host run. To retry an API request, keep the original close ID and catalog version. See [workspace operations](api.md#operation-list).

A session name cannot match the ID of another open or recently closed session. The host reserves the session name during the Undo period. If you closed a tab or pane separately, restore the session first. In the same desktop window, select **Undo** again to restore each earlier item, starting with the most recent close. Each close has its own deadline. A host restart ends the Undo period. After the deadline, the host stops the closed shells.

### Set the Undo period

Set `workspace.undo_seconds` in [config.lua](configuration.md) to an integer from `0` to `300`. Use `0` to stop shells when you close them and disable Undo. The default is `60`.

The Undo period starts when the host saves the close. The client keeps a confirmed Undo offer if it reconnects to the same host run during that period.

```lua
return {
    workspace = { undo_seconds = 30 },
}
```

For shared panes, tabs, and sessions, set the value on the host and run [`kade config reload`](configuration.md#reload-host-settings). The setting applies to all connected devices. For local panes, set it on the desktop. Changes apply to the next close. Desktop can restore the most recently closed local pane while its window stays open.

## Set host limits

Set the limits in the host's [config.lua](configuration.md). Run `kade config reload` on the host to apply the settings.

| Workspace setting | Range | Default |
| --- | --- | --- |
| `max_sessions` | 0 to 256 | 64 |
| `max_tabs_per_session` | 0 to 1024 | 64 |
| `max_tabs` | 0 to 1024 | 0 |
| `max_terminals` | 0 to 1024 | 256 |

Use `0` to remove a policy cap up to the maximum in the table. The host
applies `max_tabs_per_session` to each named session and to ungrouped tabs.
A tab can contain up to 128 panes.

A close frees a slot under `max_tabs_per_session`. To undo a tab close after
the session fills, free a slot before the Undo period ends. A closed session
still uses a session slot. If you set `max_tabs`, the host counts all tabs in
all sessions, including tabs held for Undo.

The terminal limit includes the `main` terminal, detached jobs, and shells
held for Undo. The operating system can also limit the number of terminals.
The host restores saved work after a policy limit decreases. New work
requires capacity under each applicable limit.

## Keep terminal text after a clean shutdown

While the host runs, each terminal can keep up to 100,000 lines of history in memory, with a 64 MiB storage limit. Long lines and formatting can reduce the line count. This history is available after a client reconnects.

Terminal output can contain credentials and private data. Kade leaves this option off by default. To enable it, add `restore_scrollback = true` to the `workspace` table in the host's [config.lua](configuration.md). If the host is running, run `kade config reload`. This can save text that the terminal displayed before the reload.

On a clean shutdown, the host saves up to 64 KiB of recent plain text for each open interactive pane in the workspace database. All panes share a two-second time limit. A busy pane can miss the save. Kade skips panes that show an alternate screen, such as an editor, at shutdown. The next host checks the same setting. It keeps at most 64 KiB of complete UTF-8 characters from the end of each saved entry, even if an older entry is larger. Kade removes terminal control codes and displays the text above a new prompt. It does not send the text as shell input.

If the host cannot validate the configuration or its shortcuts at startup, it leaves terminal history off. A failed reload keeps the previous setting.

This feature requires restart recovery. It does not preserve colors, images, editor state, or output from a crash. To stop saving and loading this text, remove the option and run `kade config reload`. This change does not erase old database backups.

## Program restart

Kade can restart a program in an interactive pane. A signed OSC 7577 command takes priority over a host rule. If a restart check fails, Kade opens the default shell.

### Restore a saved conversation

Run `kade skill setup` on the host with `--agent claude`, `--agent codex` or `--agent pi`. Repeat `--agent` to select more than one integration. Make sure the shell in the pane can find the agent on its `PATH`. The hook records its full path when it can. This includes tools you add in `~/.zshrc`.

Start the agent from a shell in a Kade pane. After the agent saves the conversation, leave it open when you restart the host.

- Claude Code can start with a prompt, a name (`--name` or `-n`), an effort level, and a model.
  Kade keeps the model and `--permission-mode plan` or `--permission-mode manual`.
  For example, `claude --name Review --model sonnet --permission-mode manual` reopens with
  `claude --resume <UUID> --model sonnet --permission-mode manual`.
  Kade accepts extra directories such as `claude "fix it" --add-dir ../api ../web`.
- In Codex, use `/hooks` to review the `SessionStart` and `Stop` commands.
  You can start with a prompt or use `codex resume`, `codex resume --last`, or `codex resume <UUID>`.
  When Codex lets the hook register the session, Kade keeps `--sandbox read-only` and, on versions that accept it, `--ask-for-approval untrusted`.
  If Codex creates the transcript during the first turn, the next `Stop` event can register it.
- Pi can report a session file or a session ID. For an ID, Kade requires one matching transcript in the project directory for Pi sessions.

For Claude Code and Codex, the hook supplies the session ID and transcript path.
Kade discards the initial prompt, extra directory grants, and flags that only grant more authority, such as `--yolo`.
The restored agent can ask for permission again.

Kade opens a shell in the saved directory if it cannot keep an explicit restriction.
Examples include Claude `--settings`, `--strict-mcp-config`, and tool exclusions.
Kade also skips Claude custom MCP configurations and added system instructions.
Codex options such as `--full-auto`, other sandbox modes, and other approval modes also prevent automatic restore.
Print mode, `codex exec`, other noninteractive commands, and unknown options prevent registration.
Older Claude and Codex hook records can omit restrictions and also open a shell.
To continue the conversation, resume it manually with the restrictions that you need.

Some versions of Codex start the hook without the terminal information it needs to confirm the session.
In that case, a read-only session can return to a shell after a restart.
Use `codex resume <UUID> --sandbox read-only` in that shell to keep the restriction.

Codex can also send its own signed restart command without a hook. For example, it can send `codex resume <UUID> --no-daemon` without a transcript path. Kade runs that command in an interactive shell. When you quit Codex, the shell stays open in the project directory.

Before it starts the agent, the host checks the saved executable, project directory and any reported transcript. If it cannot verify them, it opens a shell and logs the block ID and the reason. For example, if the agent updated itself while the tab was idle, resume the conversation manually in that shell.

Kade starts an interactive shell, returns to the saved directory, and starts the agent. When you quit the agent, you return to that shell. This works with Bash, Zsh, Fish, Nushell, Yash, and common `sh` and Korn shell variants. Kade passes the saved arguments as separate values.

On macOS, Zsh and Fish read the same login files as a new tab. To restore an agent in Bash, Kade starts an interactive shell and reads `/etc/profile`, then the first readable file of `~/.bash_profile`, `~/.bash_login`, and `~/.profile`. Bash treats that shell as a non-login shell. It skips `~/.bash_logout` when you exit.

To give the active Kade session a task name, run `kade session rename --current "Fix build logs"` from one of its panes.

### Set a rule for a foreground program

Create `~/.config/kade/resume-rules.json` on the host before you start it. Use a regular file that you own. Only the owner can have write access. Use absolute paths for both executables and the directory.

```json
[
  {
    "program": "/usr/bin/vim",
    "args": ["notes.txt"],
    "cwd": "/home/alex/project",
    "resume": ["/usr/bin/vim", "-S", "Session.vim"]
  }
]
```

This rule applies only when the foreground process runs the specified Vim executable with the single argument `notes.txt` in `/home/alex/project`. On restart, Kade starts Vim with `-S` and `Session.vim` in that directory. Use only files and directories that you trust.

- `args` matches all arguments after the program name, in order. Use `[]` to require no arguments. Omit `args` to accept any arguments.
- `cwd` matches one directory after Kade resolves symbolic links. It excludes subdirectories. Omit `cwd` to accept any working directory.
- `resume` gives the exact command and arguments to start. Kade does not copy arguments from the running process or expand shell expressions.

Kade checks the foreground process at clean shutdown. A completed process or a crash leaves no rule to run. At startup, Kade checks that the rule, both executable files, and the working directory still match. Remove the rule before startup to cancel a restart.

### Signed commands and restart limits

If a signed report gives a program name without a path, the host looks for it on its own `PATH`. If the search fails, it tries the login shell’s `PATH`. It skips relative search paths and the restart directory. A later change to `PATH` cannot select another program. At clean shutdown the host discards reports from processes that have exited. After a crash it can use the last saved report.

If a signed update cannot replace a command, the host removes that process's previous command. If SQLite cannot remove it, the host saves the pane name and process ID in a private file for that socket. The host tries again once a second and at clean shutdown. A successful new registration cancels the retry.

After a crash, the host applies pending deletions before it starts any shell. If it cannot read the file or complete the deletions, it stops. Check the host log and restore access to the state directory and the database. Keep the deletion file with the database. If both writes failed before a crash, the old command can remain in the database without a record of the deletion.

Kade checks executable paths, device and inode numbers, and executable change times. It checks the directory path, device, inode, and creation time. If the file system cannot report the directory creation time, Kade skips the program restart. An upgrade that replaces a program can prevent its restart. These checks do not cover programs that a script starts, changes to files inside the directory, or changes between the final check and process creation.

Kade stores workspace data and signed commands in `$XDG_STATE_HOME/kade/resume.sqlite3`. Each host socket has its own records. Kade consumes each saved command before it tries to start the program.

Set `KADE_RESUME=0` before you start the host to disable restart recovery for that run.

[Program protocol](program-integration.md) · [Restore work](../how-to/restore.md)
