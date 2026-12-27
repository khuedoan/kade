# Program restart reports

A program can tell a Linux or macOS host which command to run after a restart.
OSC 7577 registers a command for one pane. The program must save its own work.
Kade cannot reconstruct unsaved editor buffers from the terminal screen.

## Report format

With recovery enabled, the host supplies `OSC7577_TOKEN` to interactive panes. Keep the token out of logs and arguments.
The message has this form, with literal control bytes for `ESC` and `BEL`.

```text
ESC ] 7577 ; body :mac=signature BEL
```

Join the ASCII fields of `body` with colons. Use each key once.
Compute the lowercase hexadecimal SHA-256 digest of the exact body bytes, a colon and the token.
Append the result as the final `mac` field. The Kade writer limits the complete message to 16,384 bytes.

| Field | Value |
| --- | --- |
| `pid` | Decimal process ID of the owner in the terminal session |
| `time` | Unix time in seconds, within 60 seconds of the host clock |
| `argv` | Program and up to 255 arguments. Encode each string separately as unpadded base64 and join with commas. |
| `cwd` | Base64 of the working directory. If omitted, Kade checks the process directory. |
| `file` | Base64 of the agent transcript path, when required |
| `need` | Comma-separated field names the receiver must understand |
| `clear` | Send `clear=1` with the owner, time and signature to withdraw a command |

Each decoded argument and path must be UTF-8 text without control characters, at most 4096 bytes.
Do not include secrets in a restart command. The host saves the command on disk.

## Lifetime

The host checks the process and records one command per pane. It ignores old reports.
When the owner exits, its registration expires. At recovery the host consumes the saved command before launch.
If the program or directory no longer passes the [restart checks](session-restore.md#signed-commands-and-restart-limits), expect a shell.

Set `KADE_RESUME=0` before starting the host to disable recovery.
For a program that cannot send reports, use a [foreground rule](../how-to/resume-rules.md).
