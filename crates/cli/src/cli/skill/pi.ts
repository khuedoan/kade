import { statSync } from "node:fs"
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent"

function inKade(): boolean {
  const socket = process.env.KADE_SOCKET
  return Boolean(
    process.env.KADE_BLOCK && socket && statSync(socket, { throwIfNoEntry: false })?.isSocket(),
  )
}

export default function (pi: ExtensionAPI) {
  pi.on("before_agent_start", async (event) => {
    if (inKade()) {
      return { systemPrompt: event.systemPrompt + "\n__CONTEXT__" }
    }
  })

  const args = process.argv.slice(2)
  const [option] = args
  const sessionPicker = ["-c", "--continue", "-r", "--resume"]
  const canRestore = args.length === 0 ||
    (args.length === 1 && option !== undefined && sessionPicker.includes(option)) ||
    (args.length === 2 && option === "--session")
  if (!canRestore) {
    return
  }

  let reported: string | undefined
  async function report(ctx: ExtensionContext) {
    if (ctx.mode !== "tui" || !process.env.OSC7577_TOKEN || !inKade()) {
      return
    }
    const file = ctx.sessionManager.getSessionFile()
    const stat = file ? statSync(file, { throwIfNoEntry: false }) : undefined
    const transcript = stat?.isFile() ? file : undefined
    const key = JSON.stringify([ctx.cwd, transcript, stat?.dev, stat?.ino, stat?.birthtimeMs])
    if (key === reported) {
      return
    }
    const command = ["skill", "hook", "pi", String(process.pid), ctx.cwd]
    if (transcript) {
      command.push(transcript)
    }
    const result = await pi.exec("kade", command, { timeout: 1000 })
    if (result.code === 0) {
      reported = key
    }
  }

  pi.on("session_start", async (_, ctx) => report(ctx))
  pi.on("agent_start", async (_, ctx) => report(ctx))
  pi.on("agent_end", async (_, ctx) => report(ctx))
}
