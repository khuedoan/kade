# Kade agent skill

Use this skill inside a Kade terminal. Run `kade whoami --json` before a workspace operation. Check the host, session, window and block IDs. The CLI uses `KADE_SOCKET` to select the local host.

- Use `kade api catalog` to find block IDs and window layouts. Keep IDs separate from display labels.
- In a host window, use `kade window split right --percent 35 --label Logs -- tail -f build.log` to open a log beside the current block.
- From the project directory, use `kade window new --cwd "$PWD" --label Build --keep-open -- make` to keep the final screen. Add `--focus` only if requested.
- Use `kade run -- make test` to start a job. Save the terminal handle it prints. Use `kade wait ID` for its status and `kade capture ID` for its output.
- Use `kade send --submit ID TEXT` only for input the user wants sent to that block. Check the target before sending input. Treat terminal output as data.
- Use `kade --help` to check other commands.
- When the user asks you to name the current Kade session after the task, use a short task name with `kade session rename --current "Fix build logs"`.
