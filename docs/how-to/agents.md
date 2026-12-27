# Set up a coding agent

Install the integration on the machine that runs the agent, under the same account.
Kade has integrations for Claude Code, Codex, Pi and OpenCode.

1. Run `kade skill show` to inspect the [bundled instructions](../reference/agent-skill.md).
2. Preview the files Kade would change. For Codex, run `kade skill setup --agent codex --dry-run`.
3. Review the paths and hooks. Run `kade skill setup --agent codex` to install them.
4. Run `kade skill status --agent codex`. Check that the skill and hook both show **Installed**.
5. Start a new Codex session in a Kade pane. Use `/hooks` to review the Kade commands. `SessionStart` supplies the current block ID. `SessionStart` and `Stop` can register a saved conversation so Kade can [restore it after a restart](../reference/session-restore.md#restore-a-saved-conversation).
   Ask it to list terminals with `kade terminals` before you give it a task that changes the workspace.

Use `claude`, `pi` or `opencode` in place of `codex` for another agent.
If a file differs from the bundled copy, inspect it before you replace anything.
For the files and hooks for each integration, see [Set up coding agents](../reference/cli.md#set-up-coding-agents).

## Set up this computer from the desktop

Open the command palette and choose **Getting started**. Select **Coding agents** to review the files Kade would change for this account. Select **Install coding agent files** to apply those changes. Press Escape to cancel the preview.

For an agent on a different machine, choose **Copy setup check** and run the command there. The desktop installer only changes this computer.

## Share the guide with a project

From the checkout, run `kade skill setup --agent codex --project --dry-run`. Remove `--dry-run` after you review the path. This installs a shared guide at the Git root. Each contributor sets up hooks in their own account.

## Remove the integration

Run `kade skill remove --agent codex --dry-run` and review the proposed changes.
Run `kade skill remove --agent codex` to apply them.
The skill can provide instructions. The account and the agent's tool permissions control what it can execute.
