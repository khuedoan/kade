import { statSync } from "node:fs"

export const Kade = async () => ({
  "experimental.chat.system.transform": async (_, output) => {
    const socket = process.env.KADE_SOCKET
    if (process.env.KADE_BLOCK && socket && statSync(socket, { throwIfNoEntry: false })?.isSocket()) {
      output.system.push("__CONTEXT__")
    }
  },
})
