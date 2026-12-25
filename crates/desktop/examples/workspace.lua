return {
    shortcuts = { bindings = { ["alt+e"] = "Workspace monitor" } },
    panels = {
        ["Workspace monitor"] = {
            width = 400,
            render = function(ctx)
                local rows = {}
                local jobs, done = 0, 0
                for i = 1, #ctx.panes do
                    local pane = ctx.panes[i]
                    local state = pane.activity
                    if state == "working" or state == "blocked" or state == "done" or state == "error" then
                        jobs = jobs + 1
                    end
                    if state == "done" then
                        done = done + 1
                    end
                    local label = pane.focused and "› " .. pane.label or pane.label
                    rows[i] = {
                        cells = { pane.host, label, state },
                        focus = pane.key,
                    }
                end
                local panel = {
                    {
                        type = "tree", id = "panes", text = "Panes (" .. #rows .. ")",
                        children = {
                            { type = "table", columns = { "Host", "Pane", "State" }, rows = rows },
                        },
                    },
                    { type = "button", text = "Insert review note", action = "Review note" },
                    { type = "button", text = "New tab", action = "window.new" },
                }
                if jobs > 0 then
                    panel[#panel + 1] = { type = "progress", text = "Jobs done", value = done * 100 // jobs }
                end
                return panel
            end,
        },
    },
    actions = {
        ["Review note"] = {
            args = {
                checks = {
                    type = "string", prompt = "What did you check?",
                    multiple = true, placeholder = "Filter checks", confirm = "Insert",
                    choices = {
                        { id = "code", title = "Code", subtitle = "Reviewed the diff", icon = "branch" },
                        { id = "tests", title = "Tests", subtitle = "Ran the suite", icon = "terminal" },
                        { id = "docs", title = "Docs", subtitle = "Checked the examples", icon = "document" },
                    },
                },
            },
            run = function(ctx)
                local checks = ctx.args.checks
                if #checks == 0 then return end
                local note = "# Reviewed " .. checks[1]
                for i = 2, #checks do
                    note = note .. ", " .. checks[i]
                end
                return { send = note }
            end,
        },
    },
}
