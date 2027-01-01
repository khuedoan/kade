# Control a running desktop

Client control is off by default. Enable it only for a trusted workspace. Any process or device with access to that workspace can request desktop actions and open links in your browser. The client name selects a desktop. It does not authenticate the caller.

In the [desktop configuration file](configuration.md), add an entry for each trusted host. Use a different client name on each desktop. Use 1 to 64 ASCII letters, numbers, dashes, or underscores.

```lua
return {
    workspace = {
        client_control = {
            ["iroh:HOST_PUBLIC_ID"] = "laptop",
            ["socket:/run/user/1000/kade/tty.sock"] = "laptop",
        },
    },
}
```

Replace `HOST_PUBLIC_ID` with the output of `kade peer id` on the publisher. Use `local` for the server that Kade starts on this computer. For another local server, use the absolute path of its socket with symbolic links resolved. Keep only the entries you need. Remove an entry to revoke control. An invalid configuration pauses control for all hosts and stops automatic forwards.

The first window that opens a host receives commands for that client name. If you close that window, the next open window for the same host receives new commands. Closing a window cancels its open prompt. Submit a new prompt if you still need an answer.

## Report desktop interactions

Set `workspace.report_interactions = true` to send interaction events to the hosts in `workspace.client_control`. Leave it off to keep these actions local.

A [host Lua script](host-lua.md#handle-events-and-timers) can listen for three events.

| Event | When Kade sends it |
| --- | --- |
| `selection` | You finish a pointer selection, even if automatic copy is off. |
| `click` | You activate a web link in a terminal. |
| `clipboard_copy` | A terminal program writes to the clipboard. |

Ordinary clicks, manual copies and pastes do not send separate events.
Each event reports `client`, `pane` and the `process` address that the desktop displayed. The host treats this data as a report from the client. Kade omits URLs, pointer coordinates, selected text and clipboard contents. The desktop queues up to 16 events. It can discard events while the connection is busy or disconnected.

The host also reports `client_connected` and `client_disconnected` for registered desktops. Terminal events include `pane_focused`, `owner_changed`, and `pane_resized`. A focus request can leave the current controller in place. Use `owner_changed` to track control.

## Choose a client

Run these commands in a hosted terminal. The list shows one JSON string per registered desktop. If only one desktop has enabled control, you can omit `--client` from `client` and `open` commands.

```sh
kade client list
kade client do window.new --client laptop
kade client do pane.split right --client laptop
kade client focus-block main --client laptop
kade window list
kade client focus-window WINDOW_ID --client laptop
kade open ./report.pdf --client laptop
kade open 'https://example.org/' --client laptop
```

To run the same action from a Lua script, call `kade.ui.action("pane.split right", "laptop")`.
You can omit the client name when one desktop is connected.

Select the host in the desktop window first. Kade rejects control requests from a host in the background. Run `kade actions` on the desktop. Pass an ID with `client` set to `true`. A command that is unavailable in the receiving window returns an error. You can open the command palette, find panes or text, switch tabs or sessions, create tabs and panes, change the layout, and move through terminal output. Desktop rejects clipboard access, closing panes and tabs, switching hosts, and running desktop Lua functions. For a [host Lua action](cli.md#run-a-named-action) that returns a desktop command, run `kade action NAME --client laptop`.

Use the same operations from `kade lua` or the [workspace API](api.md).

```lua
for _, name in ipairs(kade.request({op = "client.list"}).records) do
    print(name)
end
kade.request({
    op = "client.action",
    client = "laptop",
    request = {action = "focus_block", block = kade.whoami().block},
})
```

Other request tables include `{action="do", name="pane.next"}`, `{action="focus_window", id="WINDOW_ID"}`, `{action="open_file", path="/tmp/report.pdf"}`, and `{action="open_url", url="https://example.org/"}`.

## Ask a question from a host script

Run this example with `kade lua` on a host that has a registered client named `laptop`. Each prompt shows the name of the host that will receive your reply. Never enter passwords, tokens, or other secrets.

```lua
local target, reason = kade.ui.choose("Build target", {"Linux", "macOS"}, "laptop")
if not target then
    print(reason)
    return
end
local label = kade.ui.input("Build label", "laptop")
if label and kade.ui.confirm("Print these settings?", "laptop") then
    print(target, label)
end
```

Pass a client name as the last argument to ask only that desktop. Omit it to ask all registered desktops. The first answer or cancellation that reaches the host closes the other copies. A desktop with a different host selected or another menu open skips the question.

- `choose` returns the selected string. Supply 1 to 48 distinct choices. Use one line of up to 128 UTF-8 bytes for each choice and each question.
- `input` returns one line of up to 1024 UTF-8 bytes. Select **Enter a reply** before typing. Press **Enter** to send the text.
- `confirm` returns `true` for **Yes** or `false` for **No**. The default is **No**.

Press **Esc** to cancel. If there is no answer, each function returns `nil` and a reason. The reason is `cancelled` for cancellation, `unavailable` if there is no matching desktop, `busy` if none can take the question, or `timeout` after two minutes. Stopping the script also closes its prompts.

## Show a picker

Use `kade.ui.pick` in a host script. This example lets you select several build targets. It returns the IDs in the order of the original list.

```lua
local targets, reason = kade.ui.pick({
    title = "Build targets",
    placeholder = "Search targets",
    multiple = true,
    confirm = "Build",
    timeout = 60,
    items = {
        { id = "linux", title = "Linux", subtitle = "Workstation",
            detail = "x86", icon = "server", selected = true },
        { id = "mac", title = "macOS", subtitle = "Laptop", icon = "laptop" },
    },
})
if not targets then
    print(reason)
    return
end
print(table.concat(targets, ", "))
```

Type to filter by ID, title, subtitle, or detail. Use **Up** and **Down** to move. Press **Enter** or click a row to select it. In a multiple selection, this changes one check mark. Filtering keeps the other selections. Click the confirmation button or press **Ctrl+Enter** or **Cmd+Enter** to submit. An empty selection returns an empty array. **Esc** cancels.

Each item needs a unique string `id`. The title defaults to the ID. A string sets both. The optional `subtitle` appears below the title. The optional `detail` appears on the right. For `icon`, use `document`, `folder`, `branch`, `terminal`, `code`, `server`, `laptop`, `database`, `package`, `globe`, `link`, `person`, `tag`, `clock`, `star`, `gear`, or `plus`.

For a single selection, omit `multiple` and `selected`. The result is the ID. Set `allow_other = true` to accept a typed answer. Select **Enter a reply** first. Select **Use typed text** to return a table with a `text` field. You cannot combine `allow_other` with `multiple`.

Both `pick` and `input` accept `title`, `placeholder`, `value`, `confirm`, and `timeout`. Use `value` for the initial filter or text. The timeout is 1 to 3,600 seconds and defaults to 120. Pass the optional desktop name after the table.

```lua
local label, reason = kade.ui.input({
    title = "Build label", value = "nightly",
    placeholder = "Enter a label", confirm = "Save", timeout = 60,
}, "laptop")
```

Use one line of up to 256 UTF-8 bytes for each label and item field. Input and filter text can use up to 1,024 bytes. A picker can contain up to 2,000 items. A single selection requires at least one item unless you set `allow_other = true`. The complete request must fit in 2 MiB.

## Open a file or link

The CLI resolves file paths on the host. Kade opens the [file preview](file-preview.md) in a shared split beside the focused pane. Other connected clients can see the path. Use the pane menu to save a copy or open the system viewer. HTTP and HTTPS URLs open in the desktop browser. The CLI reports whether the desktop accepted the request. File reads and browser launch occur separately.

For a remote loopback service, use Iroh. Allow the port with [`kade peer serve --forward PORT`](remote-access.md) first. For example, `kade open http://localhost:8080/test` binds a free desktop loopback port and sends traffic to host port 8080. Kade keeps the path, query and fragment. An automatic forward expires one hour after the last open request.

For OAuth, allow the application's callback port on the publisher. If the authorization URL contains a `redirect_uri` for `127.0.0.1` or `localhost`, Kade binds that same port on the desktop and keeps the original URL. Use an explicit non-default port. If the port is busy, the request fails before the browser opens. The callback forward expires after five minutes. An application-specific callback URI stays in the external browser URL and does not start a forward. The publisher checks port access when the browser connects.

You can stop a forward in **Forward TCP port or socket**. Manual forwards keep their original lifetime. Kade permits up to eight automatic forwards per host. Disconnecting the host closes its listeners. Automatic port forwarding requires Iroh.
