//! Compare the offline API description with requests handled by the workspace decoder.

#![cfg(feature = "schema")]

use anyhow::{Context as _, Result, ensure};
use kade_protocol::api::discovery::WORKSPACE_OPERATIONS;
use kade_protocol::api::request::ApiRequest;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::{env, fs};

fn api(args: &[&str]) -> Result<Value> {
    let output = Command::new(env!("CARGO_BIN_EXE_kade"))
        .arg("api")
        .args(args)
        .output()?;
    ensure!(output.status.success(), "{output:?}");
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[test]
fn every_method_has_a_standalone_schema() -> Result<()> {
    let all = api(&["schema"])?;
    let variants = all["oneOf"].as_array().context("request variants")?;
    let names: Vec<_> = variants
        .iter()
        .map(|v| &v["properties"]["op"]["const"])
        .collect();
    assert_eq!(names, WORKSPACE_OPERATIONS);
    assert_eq!(api(&["methods"])?["operations"], json!(names));
    for name in WORKSPACE_OPERATIONS {
        let schema = ApiRequest::schema(Some(name)).context("operation schema")?;
        assert_eq!(schema["properties"]["op"]["const"], *name);
        jsonschema::validator_for(&schema).with_context(|| (*name).to_owned())?;
    }
    assert_eq!(api(&["schema", "server.info"])?.get("$defs"), None);
    let unknown = Command::new(env!("CARGO_BIN_EXE_kade"))
        .args(["api", "schema", "unknown"])
        .output()?;
    assert_eq!(unknown.status.code(), Some(1));
    assert!(unknown.stdout.is_empty(), "expected only a diagnostic");
    Ok(())
}

#[test]
fn workspace_schema_describes_the_host_window_bound() -> Result<()> {
    use kade_protocol::api::window::MAX_HOSTED_WINDOWS;

    for (method, property) in [
        ("session.create", "initial_windows"),
        ("window.move", "selection"),
        ("window.transfer", "selection"),
        ("window.close", "selection"),
    ] {
        let schema = api(&["schema", method])?;
        assert_eq!(
            schema["properties"][property]["maxItems"],
            MAX_HOSTED_WINDOWS
        );
    }
    Ok(())
}

#[test]
fn request_shapes_match_the_decoder() -> Result<()> {
    let all = jsonschema::validator_for(&api(&["schema"])?)?;
    let launch = jsonschema::validator_for(&api(&["schema", "window.launch"])?)?;
    let id = "11111111111111111111111111111111";
    let target = json!({"kind":"split","id":id,"pane":"shell","direction":"right","percent":45,
        "anchor":{"boot":id,"block":id,"process":id}});
    let at = json!({"epoch":id,"revision":1});
    let request = json!({"op":"window.launch", "request_id":id, "target":target,
        "argv":["nvim","Cargo.toml"], "options":{"keep_open":true}});
    for value in [
        request.clone(),
        json!({"op":"server.info"}),
        json!({"op":"server.wait","target":{"kind":"session","id":id},"timeout_ms":30000}),
        json!({"op":"window.close_blocks","at":{"epoch":"1".repeat(32),"revision":1},"source":id,"close":id,"terminals":[{"boot":id,"block":id,"process":id}]}),
        json!({"op":"session.close","id":id,"close":id,"at":at}),
        json!({"op":"session.close","id":id,"close":id,"at":at,"guard":"selection"}),
        json!({"op":"session.closed"}),
        json!({"op":"client.undo_close","target":{"session":{"id":id,"close":id,"at":at}}}),
        json!({"op":"window.focus","window":id}),
        json!({"op":"block.focus","window":id,"block":id}),
        json!({"op":"block.zoom","window":id,"block":id}),
        json!({"op":"block.event","process":{"boot":id,"block":id,"process":id},"event":{"text":"hello"}}),
        json!({"op":"window.create","id":id,"layout":{"name":"Editor","blocks":[{"boot":id,"block":id,"process":id}],
              "tree":{"k":"p","i":0}}}),
    ] {
        let command = serde_json::from_value::<ApiRequest>(value.clone())?;
        assert!(all.is_valid(&value), "{value}");
        assert!(
            all.is_valid(&serde_json::to_value(command)?),
            "round trip for {value}"
        );
        assert_eq!(launch.is_valid(&value), value["op"] == "window.launch");
    }
    for (path, invalid) in [
        ("/request_id", json!("00000000000000000000000000000000")),
        (
            "/target/anchor/boot",
            json!("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
        ),
        ("/target/anchor", json!({"name":"main"})),
        ("/target/percent", json!(0)),
        ("/target/percent", json!(100)),
        ("/target/percent", json!(256)),
        ("/target/direction", json!("near")),
        ("/argv", json!([])),
        ("/argv", json!(["", "arg"])),
        ("/argv", json!(["sh", "a\0b"])),
        ("/options", json!({"unknown":true})),
        ("/op", json!("unknown")),
    ] {
        let mut value = request.clone();
        *value.pointer_mut(path).context("example field")? = invalid;
        assert!(!all.is_valid(&value) && !launch.is_valid(&value), "{value}");
        serde_json::from_value::<ApiRequest>(value)
            .err()
            .context("decoder accepted malformed request")?;
    }
    Ok(())
}

#[test]
fn initial_session_windows_use_the_terminal_launch_schema() -> Result<()> {
    let session = jsonschema::validator_for(&api(&["schema", "session.create"])?)?;
    let id = "11111111111111111111111111111111";
    let empty = json!({"op": "session.create", "id": id});
    assert!(session.is_valid(&empty));
    let pane = json!({"pane": {"cwd": "/work", "argv": ["sh", "-c", "read line"]}});
    let split = json!({"split": {
        "axis": "x", "ratio": 0.3, "first": pane,
        "second": {"split": {"axis": "y", "ratio": 0.9, "first": pane, "second": {"pane": {}}}}
    }});
    for (windows, valid) in [
        (json!([]), true),
        (
            json!([{}, {"id": id, "name": "Editor", "cwd": "/work", "argv": ["vi"],
            "options": {"env": {"LANG": "C"}, "label": "Pane", "focus": false, "keep_open": true}}]),
            true,
        ),
        (json!([{"options": {"label": 1}}]), false),
        (json!([{"argv": "vi"}]), false),
        (json!([{"argv": []}]), false),
        (json!([{"argv": ["\0"]}]), false),
        (json!([{"argv": ["printf", "", "%s"]}]), true),
        (
            json!([{"provider": {"kind": "external", "name": "vi"}}]),
            false,
        ),
        (json!([{"id": id, "name": "Split", "layout": split}]), true),
        (json!([{"layout": {"pane": {}}}]), true),
        (json!([{"layout": split, "argv": ["sh"]}]), false),
        (json!([{"layout": split, "cwd": "/work"}]), false),
        (json!([{"layout": split, "options": {}}]), false),
        (json!([{"layout": {"pane": {"argv": []}}}]), false),
        (json!([{"layout": {"pane": {"extra": true}}}]), false),
        (
            json!([{"layout": {"pane": {}, "split": split["split"]}}]),
            false,
        ),
        (
            json!([{"layout": {"split": {"axis": "x", "ratio": 0.5, "first": pane}}}]),
            false,
        ),
        (
            json!([{"layout": {"split": {"axis": "x", "ratio": 0.99, "first": pane, "second": pane}}}]),
            true,
        ),
        (
            json!([{"layout": {"split": {"axis": "x", "ratio": 0.990_001, "first": pane, "second": pane}}}]),
            false,
        ),
        (
            json!([{"layout": {"split": {"axis": "right", "ratio": 0.5, "first": pane, "second": pane}}}]),
            false,
        ),
        (
            json!([{"layout": {"split": {"axis": "x", "ratio": 0.5, "first": pane, "second": pane, "extra": true}}}]),
            false,
        ),
    ] {
        let value = json!({"op": "session.create", "id": id, "initial_windows": windows});
        assert_eq!(session.is_valid(&value), valid, "{value}");
        let decoded = serde_json::from_value::<ApiRequest>(value.clone());
        assert_eq!(decoded.is_ok(), valid, "{value}");
        if let Ok(request) = decoded {
            assert!(session.is_valid(&serde_json::to_value(request)?));
        }
    }
    Ok(())
}

#[test]
fn terminal_programs_preserve_argument_boundaries() -> Result<()> {
    let schema = jsonschema::validator_for(&api(&["schema", "terminal.run"])?)?;
    let id = "1".repeat(32);
    for (argv, valid) in [
        (json!(["tool with spaces", "", "one\ntwo", "--"]), true),
        (json!([]), false),
        (json!([""]), false),
        (json!(["to\0ol"]), false),
        (json!(["tool", "null\0byte"]), false),
    ] {
        let value = json!({"op":"terminal.run", "request_id":id, "wait":false, "argv":argv});
        let decoded = serde_json::from_value::<ApiRequest>(value.clone());
        assert_eq!(schema.is_valid(&value), valid, "{value}");
        assert_eq!(decoded.is_ok(), valid, "{value}");
        if let Ok(command) = decoded {
            assert_eq!(serde_json::to_value(command)?["argv"], argv);
        }
    }
    Ok(())
}

#[test]
fn executable_provider_requests_match_the_decoder() -> Result<()> {
    let create = jsonschema::validator_for(&api(&["schema", "block.create"])?)?;
    let call = jsonschema::validator_for(&api(&["schema", "block.method"])?)?;
    let id = "11111111111111111111111111111111";

    for (name, valid) in [("local-tool", true), ("tool/path", false), ("1tool", false)] {
        let value = json!({
            "op":"block.create","request_id":id,"provider":{"kind":"external","name":name},
        });
        assert_eq!(create.is_valid(&value), valid, "{value}");
        assert_eq!(serde_json::from_value::<ApiRequest>(value).is_ok(), valid);
    }

    for (args, valid) in [
        (json!({"enabled":true,"count":-7,"text":"ok"}), true),
        (json!({"invalid/key":true}), false),
        (json!({"count":1.5}), false),
        (json!({"text":[]}), false),
    ] {
        let value = json!({
            "op":"block.method","block":id,"request":{"method":"external","name":"test","args":args},
        });
        assert_eq!(call.is_valid(&value), valid, "{value}");
        assert_eq!(serde_json::from_value::<ApiRequest>(value).is_ok(), valid);
    }
    Ok(())
}
