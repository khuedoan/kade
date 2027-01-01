use crate::fixture::{self, Host};
use kade_protocol::api::client::{ClientAction, ClientSubscription};
use kade_protocol::api::framing;
use kade_protocol::api::framing::COMMAND;
use kade_protocol::api::request::{ApiRequest, ClientRequest, ServerRequest};
use kade_protocol::api::session::SessionCreateReceipt;
use kade_protocol::api::window::WindowView;
use kade_protocol::frame;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;
use std::{fs, thread};

pub(super) fn register(path: &Path, name: &str) -> UnixStream {
    let mut stream = UnixStream::connect(path).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();

    framing::write_command(
        &mut stream,
        &ApiRequest::Client(ClientRequest::Subscribe {
            client: name.into(),
            subscription: ClientSubscription::ControlOnly,
        }),
    )
    .unwrap();
    assert_eq!(frame::read_frame(&mut stream).unwrap(), (b'h', vec![]));

    stream
}

#[test]
fn only_interaction_subscriptions_poll_after_the_initial_heartbeat() {
    use kade_protocol::api::client::INTERACTION_POLL;

    let host = Host::new();
    let mut control_only = register(&host.socket, "laptop");

    let request = ApiRequest::Client(ClientRequest::Subscribe {
        subscription: ClientSubscription::WithInteractions,
        client: "desk".into(),
    });
    let mut desk = host.open(COMMAND, &serde_json::to_vec(&request).unwrap());
    assert_eq!(frame::read_frame(&mut desk).unwrap(), (b'h', vec![]));

    assert_eq!(
        frame::read_frame(&mut control_only).unwrap(),
        (b'h', vec![])
    );
    assert_eq!(
        frame::read_frame(&mut desk).unwrap(),
        (INTERACTION_POLL, vec![])
    );
    frame::write_frame(&mut desk, INTERACTION_POLL, b"[]").unwrap();
}

#[test]
fn a_declined_action_keeps_the_desktop_available_for_the_next_call() {
    use kade_protocol::ErrorCode;

    let host = Host::new();
    let mut desktop = register(&host.socket, "laptop");
    let command = || {
        host.command()
            .args(["client", "do", "window.new"])
            .output()
            .unwrap()
    };
    thread::scope(|scope| {
        let first = scope.spawn(command);
        next_frame(&mut desktop, COMMAND);
        ErrorCode::Rejected
            .write(&mut desktop, "No active window")
            .unwrap();
        let output = first.join().unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("Kade desktop: No active window"));

        let second = scope.spawn(command);
        next_frame(&mut desktop, COMMAND);
        frame::write_frame(&mut desktop, b'x', &[]).unwrap();
        assert!(second.join().unwrap().status.success());
    });
}

#[test]
fn client_control_routes_commands_to_one_desktop_and_expires_connections() {
    let host = Host::new();
    let list = || host.run(&["client", "list"]);
    assert_eq!(list(), "");

    let laptop = register(&host.socket, "laptop");
    let mut computer = register(&host.socket, "desk");
    assert_eq!(list(), "\"desk\"\n\"laptop\"\n");

    let ambiguous = host
        .command()
        .args(["client", "do", "sidebar.toggle"])
        .output()
        .unwrap();
    assert!(!ambiguous.status.success());
    assert!(String::from_utf8_lossy(&ambiguous.stderr).contains("--client"));

    let file = host.path("read me");
    fs::write(&file, "preview").unwrap();
    let block = fixture::observe(&host.socket)()
        .0
        .process("main")
        .unwrap()
        .block;

    let actions = [
        "window.new",
        "pane.split right",
        "terminal.scroll -3 lines",
        "pane.resize left 60",
    ]
    .map(|name| {
        let mut args = vec!["client", "do"];
        args.extend(name.split_ascii_whitespace());
        args.extend(["--client", "desk"]);
        (args, ClientAction::Do { name: name.into() })
    });
    for (args, expected) in actions.into_iter().chain([
        (
            vec!["lua", "-e", r#"kade.ui.action("pane.focus up", "desk")"#],
            ClientAction::Do {
                name: "pane.focus up".into(),
            },
        ),
        (
            vec![
                "lua",
                "-e",
                r#"kade.ui.action("window.select 00000000000000000000000000000001","desk")"#,
            ],
            ClientAction::Do {
                name: "window.select 00000000000000000000000000000001".into(),
            },
        ),
        (
            vec!["open", "--client", "desk", file.to_str().unwrap()],
            ClientAction::OpenFile {
                path: file.to_str().unwrap().into(),
            },
        ),
        (
            vec![
                "lua",
                "-e",
                r#"kade.request{op="client.action", client="desk", request={action="focus_block",block=kade.block("main").id}}"#,
            ],
            ClientAction::FocusBlock { block },
        ),
        (
            vec!["client", "focus-block", "main", "--client", "desk"],
            ClientAction::FocusBlock { block },
        ),
    ]) {
        thread::scope(|scope| {
            let output = scope.spawn(|| host.run(&args));

            loop {
                let (kind, bytes) = frame::read_frame(&mut computer).unwrap();
                if kind == b'h' {
                    continue;
                }

                assert_eq!(kind, COMMAND);
                assert_eq!(
                    serde_json::from_slice::<ClientAction>(&bytes).unwrap(),
                    expected
                );
                frame::write_frame(&mut computer, b'x', &[]).unwrap();
                break;
            }

            assert_eq!(output.join().unwrap(), "");
        });
    }

    drop(laptop);
    drop(computer);
    fixture::wait_for("client expiry", || list().is_empty().then_some(()));
}

use kade_protocol::api::client::prompt::{CLIENT_PROMPT, PROMPT_DISMISS, PROMPT_POLL};

fn next_frame(stream: &mut UnixStream, expected: u8) -> Vec<u8> {
    loop {
        let (kind, data) = frame::read_frame(stream).unwrap();
        if kind == b'h' {
            continue;
        }

        if kind == PROMPT_POLL && expected != PROMPT_POLL {
            frame::write_frame(stream, b'h', &[]).unwrap();
            continue;
        }

        assert_eq!(kind, expected);
        return data;
    }
}

#[test]
fn lua_choice_lists_reject_missing_and_out_of_range_indexes() {
    let host = Host::new();
    let script = r"
        local function pick(items) return kade.ui.pick{title='Target', items=items} end
        local function choose(items) return kade.ui.choose('Target', items) end
        for name, prompt in pairs({pick=pick, choose=choose}) do
            local _, err = prompt({[2]='B', [1]='A'})
            assert(err == 'unavailable', err)
            for case, items in ipairs({
                {'A', [0]='B'}, {'A', [-1]='B'}, {'A', [3]='B'},
                {'A', [4294967297]='B'}, {'A', extra='B'},
            }) do
                assert(not pcall(prompt, items), name .. ' accepted invalid list ' .. case)
            end
        end
    ";

    assert_eq!(host.run(&["lua", "-e", script]), "");
}

#[test]
fn script_prompts_take_one_answer_and_dismiss_other_clients() {
    let host = Host::new();
    let ask = |script: &str| host.run(&["lua", "-e", script]);
    let confirm = "local v, err = kade.ui.confirm('Continue?', 'desk'); print(err or tostring(v))";
    assert_eq!(ask(confirm), "unavailable\n");
    assert_eq!(
        ask(
            "print(pcall(function() kade.ui.pick{title='Target',items={}} end) and 'accepted' or 'rejected')"
        ),
        "rejected\n"
    );

    let mut laptop = register(&host.socket, "laptop");
    let mut desk = register(&host.socket, "desk");

    thread::scope(|scope| {
        let choice = scope.spawn(|| ask("print(kade.ui.choose('Target', {'Linux','macOS'}))"));

        for client in [&mut laptop, &mut desk] {
            let prompt = next_frame(client, CLIENT_PROMPT);
            let value: serde_json::Value = serde_json::from_slice(&prompt).unwrap();
            assert_eq!(value["choices"][1], "macOS");
            frame::write_frame(client, b'x', &[]).unwrap();
        }

        assert_eq!(ask(confirm), "busy\n");
        next_frame(&mut laptop, PROMPT_POLL);
        frame::write_frame(&mut laptop, b'm', br#""macOS""#).unwrap();
        next_frame(&mut desk, PROMPT_DISMISS);
        assert_eq!(choice.join().unwrap(), "macOS\n");
    });

    thread::scope(|scope| {
        let choice = scope.spawn(|| {
            ask(r#"
            local ids = kade.ui.pick {
                title = "Checks", multiple = true,
                items = { { id = "lint", title = "Lint", icon = "code" }, "build", "test" },
            }
            print(table.concat(ids, ","))
        "#)
        });

        for client in [&mut laptop, &mut desk] {
            let prompt = next_frame(client, CLIENT_PROMPT);
            let value: serde_json::Value = serde_json::from_slice(&prompt).unwrap();
            assert_eq!(value["items"][0]["id"], "lint");
            frame::write_frame(client, b'x', &[]).unwrap();
        }

        next_frame(&mut desk, PROMPT_POLL);
        frame::write_frame(&mut desk, b'm', br#"["lint","test"]"#).unwrap();
        next_frame(&mut laptop, PROMPT_DISMISS);
        assert_eq!(choice.join().unwrap(), "lint,test\n");
    });

    thread::scope(|scope| {
        let script = scope.spawn(|| ask(confirm));
        next_frame(&mut desk, CLIENT_PROMPT);
        frame::write_frame(&mut desk, b'x', &[]).unwrap();
        next_frame(&mut desk, PROMPT_POLL);
        frame::write_frame(&mut desk, b'c', &[]).unwrap();
        assert_eq!(script.join().unwrap(), "cancelled\n");
    });

    thread::scope(|scope| {
        let script = scope.spawn(|| {
            ask("local v,err=kade.ui.pick({title='Target',items={'Linux'},timeout=2},'desk'); print(v or err)")
        });

        next_frame(&mut desk, CLIENT_PROMPT);
        frame::write_frame(&mut desk, b'x', &[]).unwrap();

        let commands = scope.spawn(|| {
            for _ in 0..10 {
                host.run(&["client", "do", "window.new", "--client", "desk"]);
            }
        });

        let mut answered = false;
        let mut count = 0;

        while count < 10 {
            match frame::read_frame(&mut desk).unwrap().0 {
                COMMAND => {
                    thread::sleep(Duration::from_millis(40));
                    frame::write_frame(&mut desk, b'x', &[]).unwrap();
                    count += 1;
                }
                PROMPT_POLL => {
                    frame::write_frame(&mut desk, b'm', br#""Linux""#).unwrap();
                    answered = true;
                }
                b'h' => (),
                op => panic!("Unexpected desktop message {op}"),
            }
        }

        commands.join().unwrap();
        if !answered {
            next_frame(&mut desk, PROMPT_POLL);
            frame::write_frame(&mut desk, b'c', &[]).unwrap();
        }

        assert_eq!(script.join().unwrap(), "Linux\n");
    });
}

#[test]
fn stopping_a_script_dismisses_the_prompt_without_removing_control() {
    let host = Host::new();
    let mut client = register(&host.socket, "desk");
    let mut script = host
        .command()
        .args(["lua", "-e", "kade.ui.input('Label')"])
        .spawn()
        .unwrap();

    next_frame(&mut client, CLIENT_PROMPT);
    frame::write_frame(&mut client, b'x', &[]).unwrap();

    script.kill().unwrap();
    script.wait().unwrap();

    next_frame(&mut client, PROMPT_DISMISS);
    assert_eq!(host.run(&["client", "list"]), "\"desk\"\n");
}

#[test]
fn interaction_events_include_the_registered_client_and_no_clipboard_contents() {
    use kade_protocol::api::client::INTERACTION_POLL;
    use kade_protocol::api::event::Event;
    use serde_json::{Value, json};

    let host = Host::new();
    let session: SessionCreateReceipt = host.json(&["session", "new", "Build"]);
    let tab: WindowView = host.json(&["window", "new", "--session", "Build", "--focus=false"]);
    let pane = host.name(tab.layout.blocks[0]);
    let process = host.process(&pane);
    let mut watch = fixture::send(
        &host.socket,
        &ApiRequest::Server(ServerRequest::Events { ports: None }),
    );
    assert_eq!(frame::read_frame(&mut watch).unwrap().0, b'r');
    let mut next = || loop {
        match frame::read_frame(&mut watch).unwrap() {
            (b'h', _) => (),
            (b'm', record) => break serde_json::from_slice::<Value>(&record).unwrap(),
            frame => panic!("Unexpected event frame {frame:?}"),
        }
    };

    let request = ApiRequest::Client(ClientRequest::Subscribe {
        subscription: ClientSubscription::WithInteractions,
        client: "desk".into(),
    });
    let mut client = host.open(COMMAND, &serde_json::to_vec(&request).unwrap());
    assert_eq!(frame::read_frame(&mut client).unwrap().0, b'h');
    let connected = next();
    let Event::Client(client_event) = serde_json::from_value(connected.clone()).unwrap() else {
        panic!("missing client registration")
    };
    let id = client_event.source.id;
    assert_eq!(
        connected,
        json!({"kind":"client_connected","client":"desk","registration":id})
    );

    thread::scope(|scope| {
        let prompt = scope.spawn(|| {
            host.run(&[
                "lua",
                "-e",
                "local answer = kade.ui.confirm('Continue?', 'desk'); print(answer)",
            ])
        });

        next_frame(&mut client, CLIENT_PROMPT);
        frame::write_frame(&mut client, b'x', &[]).unwrap();

        next_frame(&mut client, INTERACTION_POLL);
        let events = ["clipboard_paste", "selection", "click", "clipboard_copy"]
            .map(|kind| json!({"kind":kind,"pane":pane,"process":process}));
        frame::write_frame(
            &mut client,
            INTERACTION_POLL,
            &serde_json::to_vec(&events).unwrap(),
        )
        .unwrap();
        for kind in ["selection", "click", "clipboard_copy"] {
            let report = next();
            let Event::Interaction(event) = serde_json::from_value(report.clone()).unwrap() else {
                panic!("missing {kind} event")
            };
            assert_eq!(event.details.source.id, id);
            assert_eq!(
                report,
                json!({
                    "kind":kind, "client":"desk", "registration":id,
                    "pane":pane, "process":process, "session":session.id
                })
            );
        }

        next_frame(&mut client, PROMPT_POLL);
        frame::write_frame(&mut client, b'm', b"true").unwrap();
        assert_eq!(prompt.join().unwrap(), "true\n");
    });

    assert_eq!(frame::read_frame(&mut client).unwrap().0, INTERACTION_POLL);
    frame::write_frame(
        &mut client,
        INTERACTION_POLL,
        &serde_json::to_vec(
            &json!([{"kind":"clipboard_copy","pane":pane,"process":process,"text":"private"}]),
        )
        .unwrap(),
    )
    .unwrap();

    assert_eq!(
        next(),
        json!({"kind":"client_disconnected","client":"desk","registration":id})
    );
}
