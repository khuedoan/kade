# Program status reports

A program can send an OSC 7501 sequence to its terminal to report activity.
Run this example in a Kade pane. The delay keeps the report visible before the shell draws a new prompt.

```sh
printf '\033]7501;state=working:id=build:progress=42\007'
sleep 3
printf '\033]7501;state=done:id=build:msg=QnVpbGQgZmluaXNoZWQ=\007'
```

## Fields

Start with `ESC ] 7501 ;`, separate ASCII `key=value` fields with a colon and end with `BEL`.
A new report with the same ID replaces the previous report.

| Field | Value |
| --- | --- |
| `state` | `idle`, `working`, `blocked`, `done`, `error` or `clear` |
| `id` | Optional path of up to eight segments separated by `/`. The whole path can contain up to 128 bytes. |
| `app` | One segment that identifies the program |
| `kind` | For `blocked`, use `permission`, `question` or `auth` |
| `progress` | Percentage from 0 to 100 for `working` or `blocked` |
| `title`, `msg` | Base64 of UTF-8 text without control characters. Limits after decoding are 192 and 2048 bytes, respectively. |
| `padding`, `header` | Optional display hints for padding from 0 to 32 and a header color |

A segment contains 1 to 32 ASCII letters, digits or characters from `_.+-`.
Send `state=clear:id=build` to remove `build` and its children.
Send `state=clear` to remove all reports in the pane. A shell prompt marker can also clear reports.

## Capability query

An interactive program can send `ESC ] 7501 ; ? BEL` and read the supported states and kinds from terminal input.
Only send the query if your program can read the reply. For the desktop display, see [Program activity](activity.md).

## Terminal metadata

Use `kade block call BLOCK_ID metadata` to read one terminal's metadata.
The host keeps the title, working directory, application status and progress
even when no viewer displays the terminal. An OSC 9;4 progress report takes
priority over the program percentage until the program clears it or the shell
shows a new prompt.

The host samples TCP listener ports and, on Unix, the foreground process group
leader when clients subscribe to activity. All subscribers share one sample
per two-second heartbeat. A block call requests a fresh sample. The foreground
record contains the executable name, PID and an OS start stamp. It excludes
arguments and environment variables. The record is absent if the host cannot
verify ownership of the foreground process.

A device with access to the workspace can read this metadata. The port list
does not grant permission to open a tunnel. Titles and reported directories
are display text from the running application.
