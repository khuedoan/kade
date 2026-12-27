# Terminal program integration

On macOS and Linux, programs in local and hosted panes can send [OSC 7501](https://www.superlogical.com/rex/docs/build/program-status) reports. Select the bell to watch reports in the [Activity sidebar](activity.md#watch-reports-beside-the-terminal). A program can send `ESC ] 7501 ; ? BEL` to query the supported states. A shell can send `ESC ] 133 ; A BEL` at a prompt to clear temporary reports.

The sidebar and search work without system notifications. OSC 9 and OSC 777 [request a notification](terminal-input.md#enable-terminal-notifications) from an attached pane. They do not set program status.

To receive alerts for local or hosted panes, set [`workspace.program_notifications = true`](activity.md). When Kade is in the background or a different host is selected, it can notify you if a program needs attention, reports an error, or finishes. Select the notification to open the pane. Kade skips the initial report after it connects.

A program can request padding and a header color in its OSC 7501 status. Set `padding` to an integer from 0 through 32 logical pixels and `header` to six hexadecimal RGB digits. A new report without those fields restores the configured appearance. The OSC 7501 specification does not define these two fields, so other terminals ignore them.

```sh
printf '\033]7501;state=working:padding=4:header=244B65\033\\'
```

On a workspace host, a program can use OSC 7577 to register a signed restart command. The host checks the terminal, process, and token. The host consumes the saved command before it tries to start the program again.

See [status reports and restart limits](#status-reports-and-restart).

A shell can send OSC 133 prompt marks. Kade uses those marks for **Previous prompt** and **Next prompt**. Use a shell with built-in prompt marks or configure its shell integration. [Ghostty shell integration](https://ghostty.org/docs/features/shell-integration)

## Inline terminal images

Kade displays static and animated images in local and remote desktop panes. Send RGB, RGBA, or PNG data through the [Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/) with direct transfer (`t=d`). Use `c` and `r` to set the width and height in terminal cells. Kade scales the image when the font size changes.

Run this command to draw an orange rectangle ten columns wide and four rows high.

```sh
printf '\033_Ga=T,t=d,f=24,s=1,v=1,c=10,r=4,q=2;/4wA\033\\'
```

Each terminal screen has 3 MiB of image storage. A decoded PNG uses four bytes per pixel. Keep each side at or below 4096 pixels and split large transmissions into chunks of at most 4096 base64 characters. The desktop accepts image data directly. The [Linux host](file-preview.md#display-images-in-terminal-output) can also read approved files and shared memory. Kade supports animation frames and Unicode placeholders with direct transfer.

## Terminal environment and restart

Kade sets `TERM=xterm-256color`, `COLORTERM=truecolor`, and `TERM_PROGRAM=Kade` in new panes. Programs can read `TERM_PROGRAM_VERSION` for the Kade version. On macOS, Kade selects UTF-8 if `LC_ALL`, `LC_CTYPE`, and `LANG` are all empty or unset.

## Status reports and restart

Run these commands one at a time in a local or hosted shell. If the shell sends a prompt marker, it can clear the report as soon as the command ends.

```sh
printf '\033]7501;state=working:progress=42\007'
printf '\033]7501;state=done:msg=QnVpbGQgZmluaXNoZWQ=\007'
printf '\033]7501;state=clear\007'
```

Programs that support [OSC 7577](https://www.superlogical.com/rex/docs/build/program-resume) can register a signed argument vector and optional working directory for a host restart. The host verifies the per-PTY token, timestamp and owning process. It persists one hint per pane in a private SQLite database under `$XDG_STATE_HOME/kade` (default `~/.local/state/kade`). It consumes a hint before starting the program. Set `KADE_RESUME=0` before launching the host to disable registration and restoration.

See the field definitions for [program status](program-status.md) and [program restart](program-resume.md).

For programs that send no restart report, see [foreground program rules](session-restore.md#set-a-rule-for-a-foreground-program) and [restart limits](session-restore.md#signed-commands-and-restart-limits).
