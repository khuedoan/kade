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

#[test]
fn divider_ratios_match_the_decoder() -> Result<()> {
    let schema = jsonschema::validator_for(&api(&["schema", "window.resize"])?)?;
    let id = "11111111111111111111111111111111";
    let second = "22222222222222222222222222222222";
    for ratio in [0.0, 0.009_999, 0.01, 0.503_29, 0.99, 0.990_001, 1.0, 50.0] {
        let request = json!({"op":"window.resize","id":id,"resize":{
            "mode":"divider","first":{"boot":id,"block":id,"process":id},"second":{"boot":id,"block":second,"process":second},"ratio":ratio
        }});
        let valid = (0.01..=0.99).contains(&ratio);
        assert_eq!(schema.is_valid(&request), valid, "{request}");
        assert_eq!(serde_json::from_value::<ApiRequest>(request).is_ok(), valid);
    }
    Ok(())
}

#[test]
fn a_detached_move_requires_an_explicit_source_and_request_id() -> Result<()> {
    let schema = jsonschema::validator_for(&api(&["schema", "block.move"])?)?;
    let id = "1".repeat(32);
    let input = json!({
        "op":"block.move","request_id":id,"from":null,
        "pane":{"boot":id,"block":id,"process":id},
        "to":{"kind":"split","id":id,"axis":"x"}
    });
    assert!(schema.is_valid(&input));
    let request = serde_json::from_value::<ApiRequest>(input.clone())?;
    assert_eq!(
        serde_json::to_value(request)?.get("from"),
        Some(&json!(null))
    );
    for field in ["request_id", "from"] {
        let mut incomplete = input.clone();
        incomplete.as_object_mut().unwrap().remove(field);
        assert!(!schema.is_valid(&incomplete), "{incomplete}");
        assert!(serde_json::from_value::<ApiRequest>(incomplete).is_err());
    }
    Ok(())
}

#[test]
fn split_moves_accept_one_exact_anchor_and_a_bounded_ratio() -> Result<()> {
    let schema = jsonschema::validator_for(&api(&["schema", "block.move"])?)?;
    let id = "1".repeat(32);
    let pane = json!({"boot":id,"block":"2".repeat(32),"process":"3".repeat(32)});
    let anchor = json!({"boot":id,"block":"4".repeat(32),"process":"5".repeat(32)});
    for (fields, valid) in [
        (json!({}), true),
        (json!({"after":anchor}), true),
        (json!({"anchor":anchor,"side":"before","ratio":0.01}), true),
        (json!({"anchor":anchor,"side":"after","ratio":0.99}), true),
        (json!({"anchor":anchor,"ratio":0.345_678}), true),
        (json!({"anchor":anchor,"after":anchor}), false),
        (json!({"anchor":anchor["block"]}), false),
        (json!({"anchor":{"block":id,"boot":id}}), false),
        (json!({"side":"leading"}), false),
        (json!({"axis":"left"}), false),
        (json!({"ratio":0.009_999}), false),
        (json!({"ratio":0.990_001}), false),
        (json!({"ratio":"30"}), false),
        (json!({"kind":"new_window","side":"before"}), false),
    ] {
        let mut to = json!({"kind":"split","id":id,"axis":"y"});
        to.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let input = json!({"op":"block.move","request_id":id,"pane":pane,"from":id,"to":to});
        let decoded = serde_json::from_value::<ApiRequest>(input.clone());
        assert_eq!(decoded.is_ok(), valid, "{input}");
        assert_eq!(schema.is_valid(&input), valid, "{input}");
        if let Ok(request) = decoded {
            let output = serde_json::to_value(request)?;
            assert!(schema.is_valid(&output), "{output}");
            assert_eq!(
                output["to"]["side"],
                fields["side"].as_str().unwrap_or("after")
            );
            assert_eq!(output["to"]["ratio"], fields["ratio"]);
            if fields.get("after").is_some() || fields.get("anchor").is_some() {
                assert_eq!(output["to"]["anchor"], anchor);
            }
        }
    }
    Ok(())
}

#[test]
fn workspace_keys_match_the_decoder() -> Result<()> {
    let all = jsonschema::validator_for(&api(&["schema"])?)?;
    let key = "11111111111111111111111111111111";
    for id in [
        key,
        "00000000000000000000000000000000",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "Release",
    ] {
        let canonical = id == key;
        for (request, valid) in [
            (json!({"op":"window.rename","id":id}), canonical),
            (
                json!({"op":"window.rename","id":id,"name":"Review"}),
                canonical,
            ),
            (
                json!({"op":"block.move","request_id":key,"pane":{"boot":key,"block":key,"process":key},"from":key,"to":{"kind":"new_window","id":id}}),
                canonical,
            ),
            (
                json!({"op":"block.move","request_id":key,"pane":{"boot":key,"block":key,"process":key},"from":key,"to":{"kind":"split","id":id,"axis":"x"}}),
                canonical,
            ),
            (
                json!({"op":"block.move","request_id":key,"pane":{"boot":key,"block":key,"process":key},"from":key,"to":{"kind":"new_window","id":id,"axis":"x"}}),
                false,
            ),
            (
                json!({"op":"client.resolve_undo","selector":{"window":id}}),
                canonical,
            ),
            (
                json!({"op":"window.move","selection":[id],"before":key}),
                canonical,
            ),
            (
                json!({"op":"window.move","selection":[key],"before":id}),
                canonical,
            ),
            (json!({"op":"session.create","id":id}), canonical),
            (
                json!({"op":"session.rename","id":id,"name":"Build"}),
                canonical,
            ),
            (json!({"op":"session.delete","id":id}), canonical),
            (json!({"op":"session.move","id":id}), canonical),
            (json!({"op":"session.move","id":key,"before":id}), canonical),
            (
                json!({"op":"server.wait","target":{"kind":"session","id":id}}),
                canonical,
            ),
            (
                json!({"op":"terminal.run","request_id":key,"session":id,"wait":false}),
                canonical,
            ),
            (
                json!({"op":"window.launch","request_id":key,"target":{"kind":"new_window","id":key,"session":id}}),
                canonical,
            ),
            (
                json!({"op":"window.transfer","selection":[key],"session":id}),
                canonical,
            ),
            (
                json!({"op":"window.close_blocks","at":{"epoch":"1".repeat(32),"revision":1},"source":key,"terminals":[{"boot":key,"block":key,"process":key}],"close":id}),
                canonical,
            ),
            (
                json!({"op":"window.close","at":{"epoch":"1".repeat(32),"revision":1},"selection":[key],"close":id}),
                canonical,
            ),
            (
                json!({"op":"client.undo_close","target":{"blocks":id}}),
                canonical,
            ),
            (
                json!({"op":"client.undo_close","target":{"selection":id}}),
                canonical,
            ),
        ] {
            assert_eq!(
                all.is_valid(&request),
                valid,
                "schema accepted the wrong target in {request}"
            );
            assert_eq!(
                serde_json::from_value::<ApiRequest>(request.clone()).is_ok(),
                valid,
                "wire target in {request}"
            );
        }
    }
    Ok(())
}

#[test]
fn session_close_and_undo_require_the_exact_identity() -> Result<()> {
    let schema = jsonschema::validator_for(&api(&["schema"])?)?;
    let key = "11111111111111111111111111111111";
    let at = json!({"epoch":key,"revision":1});
    let close = json!({"op":"session.close","id":key,"close":key,"at":at});
    let undo =
        json!({"op":"client.undo_close","target":{"session":{"id":key,"close":key,"at":at}}});
    for value in [&close, &undo] {
        assert!(schema.is_valid(value));
        serde_json::from_value::<ApiRequest>(value.clone())?;
    }

    for invalid in [
        json!({"op":"session.close","id":key}),
        json!({"op":"session.close","id":key,"close":key}),
        json!({"op":"session.close","id":"Work","close":key,"at":at}),
        json!({"op":"session.close","id":key,"close":"Work","at":at}),
        json!({"op":"client.undo_close","target":{"session":key}}),
        json!({"op":"client.undo_close","target":{"session":{"id":key,"close":key}}}),
        json!({"op":"client.undo_close","target":{"session":{"id":"Work","close":key,"at":at}}}),
        json!({"op":"client.undo_close","target":{"session":{"id":key,"close":"Work","at":at}}}),
    ] {
        assert!(!schema.is_valid(&invalid), "{invalid}");
        assert!(serde_json::from_value::<ApiRequest>(invalid).is_err());
    }
    Ok(())
}

#[test]
fn undo_requires_a_resolved_target_and_lookup_accepts_only_a_selector() -> Result<()> {
    let schema = jsonschema::validator_for(&api(&["schema"])?)?;
    let key = "11111111111111111111111111111111";
    let version = json!({"epoch":key,"revision":1});
    for value in [
        json!({"op":"client.resolve_undo","selector":"latest"}),
        json!({"op":"client.resolve_undo","selector":{"window":key}}),
        json!({"op":"client.undo_close","target":{"resolved":{"version":version}}}),
        json!({"op":"client.undo_close","target":{"resolved":{"version":version,"window":key}}}),
    ] {
        assert!(schema.is_valid(&value), "{value}");
        serde_json::from_value::<ApiRequest>(value)?;
    }
    for invalid in [
        json!({"op":"client.resolve_undo"}),
        json!({"op":"client.resolve_undo","selector":{"window":"Work"}}),
        json!({"op":"client.undo_close"}),
        json!({"op":"client.undo_close","target":null}),
        json!({"op":"client.undo_close","target":{"window":key}}),
        json!({"op":"client.undo_close","target":{"resolved":{"window":key}}}),
        json!({"op":"client.undo_close","target":{"resolved":{"version":{"revision":1}}}}),
    ] {
        assert!(!schema.is_valid(&invalid), "{invalid}");
        assert!(serde_json::from_value::<ApiRequest>(invalid).is_err());
    }
    Ok(())
}

#[test]
fn operation_list() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/api.md");
    let source = fs::read_to_string(&path)?;
    let (_, after_header) = source
        .split_once("| Behavior and reply |\n| --- | --- | --- | --- |\n")
        .context("operation list")?;
    let (table, _) = after_header
        .split_once("\n\n")
        .context("end of operation list")?;
    let mut rows = String::new();
    let schema = api(&["schema"])?;
    let mut variants: BTreeMap<_, _> = schema["oneOf"]
        .as_array()
        .context("operations")?
        .iter()
        .map(|v| {
            (
                v["properties"]["op"]["const"].as_str().expect("operation"),
                v,
            )
        })
        .collect();
    for row in table.lines() {
        let (op, rest) = row.split_once(" | ").context("operation name")?;
        let (_, reply) = rest.rsplit_once(" | ").context("operation reply")?;
        let name = op.trim_start_matches("| `").trim_end_matches('`');
        let request = variants
            .remove(name)
            .with_context(|| format!("duplicate or unknown operation {name}"))?;
        let required = request["required"].as_array().context("required fields")?;
        let properties = request["properties"].as_object().context("properties")?;
        let (required, optional): (Vec<_>, Vec<_>) = properties
            .keys()
            .map(String::as_str)
            .filter(|key| *key != "op")
            .partition(|key| required.iter().any(|field| field == *key));
        writeln!(
            rows,
            "{op} | {} | {} | {reply}",
            fields(required),
            fields(optional)
        )?;
    }
    ensure!(
        variants.is_empty(),
        "Missing operation rows for {:?}",
        variants.keys()
    );
    if env::var("KADE_UPDATE_API").as_deref() == Ok("1") {
        fs::write(path, source.replace(table, rows.trim_end()))?;
    } else {
        assert_eq!(table, rows.trim_end(), "run just api-reference");
    }
    Ok(())
}

fn fields(mut names: Vec<&str>) -> String {
    if names.is_empty() {
        return "None".into();
    }
    names.sort_unstable();
    format!("`{}`", names.join("`, `"))
}

#[test]
fn relative_focus_requires_a_scope_and_accepts_only_cardinal_directions() -> Result<()> {
    let schema = jsonschema::validator_for(&api(&["schema"])?)?;
    let id = "11111111111111111111111111111111";
    for (value, valid) in [
        (json!({"op":"session.focus_next_pane","id":null}), true),
        (json!({"op":"session.focus_previous_pane","id":null}), true),
        (json!({"op":"session.focus_next_window","id":null}), true),
        (
            json!({"op":"session.focus_previous_window","id":null}),
            true,
        ),
        (
            json!({"op":"session.focus_direction","id":null,"direction":"left"}),
            true,
        ),
        (json!({"op":"session.focus_next_pane"}), false),
        (
            json!({"op":"session.focus_next_pane","id":null,"direction":"left"}),
            false,
        ),
        (
            json!({"op":"session.focus_next_pane","id":{"kind":"ungrouped"}}),
            false,
        ),
        (json!({"op":"session.focus_next_pane","id":id}), true),
        (
            json!({"op":"session.focus_previous_pane","id":id,"wrap":true}),
            true,
        ),
        (
            json!({"op":"session.focus_next_window","id":id,"wrap":false}),
            true,
        ),
        (json!({"op":"session.focus_previous_window","id":id}), true),
        (
            json!({"op":"session.focus_direction","id":id,"direction":"up","wrap":true}),
            true,
        ),
        (json!({"op":"session.focus_direction","id":id}), false),
        (
            json!({"op":"session.focus_direction","id":id,"direction":"best_fit"}),
            false,
        ),
        (
            json!({"op":"session.focus_direction","direction":"up"}),
            false,
        ),
        (
            json!({"op":"session.focus_next_pane","id":id,"direction":"up"}),
            false,
        ),
        (
            json!({"op":"session.focus_next_pane","id":id,"wrap":1}),
            false,
        ),
        (
            json!({"op":"session.focus_previous_window","id":"Work"}),
            false,
        ),
    ] {
        assert_eq!(schema.is_valid(&value), valid, "{value}");
        assert_eq!(
            serde_json::from_value::<ApiRequest>(value.clone()).is_ok(),
            valid,
            "{value}"
        );
    }
    Ok(())
}
