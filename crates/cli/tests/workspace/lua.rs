use crate::fixture::{self, Host};
use std::path::Path;
use std::process::Command;
use std::{env, fs};

#[test]
fn a_saved_pane_handle_cannot_follow_a_reused_split_name() {
    let host = Host::new();
    host.run(&[
        "lua",
        "-e",
        r#"
        local tab = "12345678123456781234567812345678"
        local first = kade.request {
            op = "window.launch", request_id = string.rep("a", 32),
            target = {kind = "new_window", id = tab}
        }.records[1]
        local function split(key)
            return kade.request {
                op = "window.launch", request_id = string.rep(key, 32),
                target = {
                    kind = "split", id = tab, anchor = first.terminal.process,
                    pane = "build", direction = "right", percent = 50
                }
            }
        end
        local old = split("b").records[1].terminal.process
        local pane = kade.block("build")
        assert(pane.id == old.block and pane.name == "build")
        local events = kade.events()
        local function contains_build(snapshot)
            for _, entry in ipairs(snapshot.terminals) do
                if entry.name == "build" then return true end
            end
        end
        assert(contains_build(events()))
        pane:send("exit\r")
        repeat until not contains_build(events())
        split("c")
        local current = kade.block("build")
        assert(pane:matches(old))
        assert(not current:matches(old))
        assert(not pcall(pane.send, pane, "echo wrong\r"), "reused input target")
        assert(not pcall(pane.capture, pane), "reused output target")
        assert(not pcall(kade.adopt_layout, "Old", pane), "reused layout target")
        local watched, reason = pcall(kade.subscribe, {ports = pane})
        assert(not watched and tostring(reason):find("original terminal closed"), "reused ports target")
        local function reject_stale(command)
            local ok, error = pcall(kade.request, command)
            assert(not ok and tostring(error):find("original terminal closed"), command.op .. " " .. tostring(error))
        end
        for _, command in ipairs({
            {op = "block.rename", label = "Wrong"},
            {op = "terminal.ports"},
            {op = "filesystem.worktrees"},
            {op = "filesystem.resolve", paths = {"main.rs"}},
        }) do
            command.terminal = old
            reject_stale(command)
        end
        reject_stale({op = "window.close_blocks", source = tab, terminals = {old},
            close = string.rep("d", 32), at = {epoch = old.boot, revision = 0}})
        local anchor = first.terminal.process
        local dest = string.rep("e", 32)
        for _, command in ipairs({
            {op = "window.arrange", id = tab, pane = old, target = anchor, placement = "swap"},
            {op = "window.arrange", id = tab, pane = old, target = anchor, placement = "left"},
            {op = "window.resize", id = tab, resize = {mode = "divider", first = anchor, second = old, ratio = 0.4}},
            {op = "window.layer", id = tab, edit = {mode = "dock", pane = old}},
            {op = "block.move", request_id = dest, pane = old, from = tab, to = {kind = "new_window", id = dest}},
            {op = "window.create", id = dest, layout = {name = "Stale", blocks = {old}, tree = {k = "p", i = 0}}},
            {op = "window.launch", request_id = dest, target = {
                kind = "split", id = tab, pane = "other", anchor = old, direction = "right", percent = 50
            }},
            {op = "window.launch", request_id = dest, target = {kind = "new_window", id = dest, inherit_from = old}},
        }) do
            reject_stale(command)
        end
        current:send("echo current\r")
    "#,
    ]);
}

#[test]
fn a_retry_after_a_job_exits_returns_its_original_receipt() {
    let host = Host::new();
    let log = host.path("runs");
    host.run(&["lua", "-e", r#"
        local request = {
            op = "terminal.run", request_id = string.rep("e", 32), wait = true,
            cwd = kade.cwd, argv = {"/bin/sh", "-c", 'echo once >> "$1"; exit 7', "sh", kade.args[1]}
        }
        local first = kade.request(request)
        for n = 1, 33 do
            kade.request {
                op = "terminal.run", request_id = string.format("%032x", n), wait = true,
                argv = {"/bin/sh", "-c", "exit 0"}
            }
        end
        local repeated = kade.request(request)
        assert(first.code == 7 and repeated.code == 7)
    "#, log.to_str().unwrap()]);
    assert_eq!(fs::read_to_string(log).unwrap(), "once\n");
}

#[test]
fn script_observes_catalog_updates_and_captures_a_finished_program() {
    let host = Host::new();
    let script = r#"
        local events = kade.events()
        local initial = events()
        local id = "12345678123456781234567812345678"
        local created = kade.request {
            op = "session.create", id = id, name = kade.args[1]
        }
        assert(created.records[1].name == "Release")
        local updated = events()
        assert(updated.revision > initial.revision)
        assert(updated.sessions[1].id == id)
        assert(kade.catalog().sessions[1].name == "Release")
        assert(kade.request {op = "session.list"}.records[1].name == "Release")
        local job = kade.request {
            op = "terminal.run", request_id = id, argv = {"/bin/sh", "-c", "printf lua-output; exit 7"},
            cwd = kade.cwd, wait = true
        }
        assert(job.code == 7)
        local captured = kade.request {op = "terminal.capture", terminal = job.records[1].process}
        assert(captured.output:match("lua%-output"))
        print("script verified")
    "#;

    let output = host.run(&["lua", "-e", script, "Release"]);
    assert_eq!(output.trim(), "script verified");
}

#[test]
fn event_callbacks_and_timers_run_after_the_script_chunk_returns() {
    let host = Host::new();
    let script = r#"
        local id = "12345678123456781234567812345678"
        local events, ticks = 0, 0
        local function finish()
            if events == 2 and ticks == 2 then kade.stop() end
        end
        local observer
        observer = kade.on("*", function(event)
            assert(event.session == id)
            events = events + 1
            if events == 1 then
                assert(event.kind == "session_created")
                kade.request {op = "session.rename", id = id, name = "New name"}
            else
                assert(event.kind == "session_renamed" and event.name == "New name")
                assert(kade.cancel(observer))
                assert(not kade.cancel(observer))
                local reply, reason = kade.ui.confirm("Continue?")
                assert(reply == nil and reason == "unavailable")
                finish()
            end
        end)
        kade.after(1, function()
            kade.request {op = "session.create", id = id, name = "Old name"}
        end)
        local timer
        timer = kade.every(1, function()
            ticks = ticks + 1
            if ticks == 2 then
                assert(kade.cancel(timer))
                finish()
            end
        end)
        local cancelled = kade.after(1, function() error("Cancelled timer ran") end)
        assert(kade.cancel(cancelled))
        kade.after(5000, function() error("Event loop did not stop") end)
    "#;

    let mut child = fixture::Process(host.command().args(["lua", "-e", script]).spawn().unwrap());
    let status = child.wait("Lua callbacks");
    assert!(status.success());
}

#[test]
fn jobs_run_in_the_selected_session_and_keep_terminal_output_and_exit_status() {
    let host = Host::new();
    let script = r#"
        local id = "12345678123456781234567812345678"
        kade.request {op = "session.create", id = id, name = "Build"}
        local session = kade.session("build")
        assert(session.id == id)
        local job = session:run {
            argv = {"/bin/sh", "-c", 'read -r line; printf "%s_%s" "$LABEL" "$line"; exit 124'},
            env = {LABEL = "session"}
        }
        assert(job.window:snapshot().session == id)
        local state, code = job:status()
        assert(state == "running" and code == nil)
        local result, reason = job:wait(0)
        assert(result == nil and reason == "timeout")
        job.block:send("continued\r")
        result, reason = job:wait(5000)
        assert(result == 124 and reason == nil)
        state, code = job:status()
        assert(state == "exited" and code == 124)
        assert(job:output():match("session_continued"))
        local pane = kade.block(job.block.id)
        assert(pane:capture() == job:output())
    "#;

    host.run(&["lua", "-e", script]);
}

#[test]
fn scripts_adopt_live_panes_with_a_declarative_layout() {
    let host = Host::new();
    let script = r#"
        local job = kade.run {argv = {"/bin/sh", "-c", "read -r line"}}
        assert(job.window == nil)
        local root = {axis = "x", ratio = 0.65, first = "main", second = job.block}
        local valid = pcall(kade.adopt_layout, "Invalid", {
            axis = "x", first = "main", second = kade.block("main"),
        })
        assert(not valid)
        local tab = kade.adopt_layout("Development", root)
        local entry = tab:snapshot()
        assert(entry.id == tab.id)
        assert(entry.layout.name == "Development")
        assert(entry.layout.blocks[1] == kade.block("main").id and entry.layout.blocks[2] == job.block.id)
        local layout = entry.layout.tree
        assert(layout.d == "x" and layout.r == 0.65 and layout.a.i == 0 and layout.b.i == 1)
        assert(kade.adopt_layout("Development", root).id == tab.id)
        job.block:send("done\r")
        assert(job:wait(5000) == 0)
    "#;

    host.run(&["lua", "-e", script]);
}
