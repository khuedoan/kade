use crate::fixture::Host;
use anyhow::Result;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_protocol::api::framing::{CHECKED_COMMAND, COMMAND};
use kade_protocol::{ErrorCode, Rejection, frame};
use serde_json::{Value, json};
use std::io::{self, Read as _};
use std::process::Stdio;

const WINDOW_BUILD: &str = r#"{
        "op":"window.build",
        "request_id":"11111111111111111111111111111111",
        "session":null,
        "window":{"layout":{"split":{
            "axis":"x","ratio":2,
            "first":{"pane":{"argv":["PRIVATE"]}},"second":{"pane":{}}
        }}}
    }"#;

const WINDOW_SPLIT: &str = r#"{
        "op":"window.split",
        "request_id":"11111111111111111111111111111111",
        "target":{
            "id":"22222222222222222222222222222222",
            "pane":"PRIVATE","direction":"right",
            "anchor":{
                "boot":"33333333333333333333333333333333",
                "block":"44444444444444444444444444444444",
                "process":"55555555555555555555555555555555"
            }
        },
        "layout":{"split":{"axis":"x","ratio":2,"first":{"pane":{}},"second":{"pane":{}}}}
    }"#;

fn malformed_layouts() -> Result<[(String, &'static str); 9]> {
    const PERCENT: &str = "Set `percent` to a whole number from 1 through 99";
    const ARGV: &str = "Set `argv` to an array that starts with a nonempty program name";

    let mut split: Value = serde_json::from_str(WINDOW_SPLIT)?;
    split["layout"]["split"]["ratio"] = json!(0.5);
    let percent = [json!(0), json!(100), json!(40.5)].map(|value| {
        let mut command = split.clone();
        command["target"]["percent"] = value;
        (command.to_string(), PERCENT)
    });
    let mut no_program = split.clone();
    no_program["layout"] = json!({"pane": {"argv": []}});
    let mut bad_id = split.clone();
    bad_id["target"]["id"] = json!("PRIVATE");
    let missing_second = split["target"]["anchor"].take();
    split["target"]["anchor"] = json!({"first": missing_second});
    let [zero, hundred, fractional] = percent;
    Ok([
        zero,
        hundred,
        fractional,
        (no_program.to_string(), ARGV),
        (bad_id.to_string(), "32 lowercase hexadecimal digits"),
        (
            r#"{"op":"window.focus","window":"00000000000000000000000000000000"}"#.into(),
            "nonzero",
        ),
        (
            r#"{"op":"session.create","id":"11111111111111111111111111111111","initial_windows":[{},{"PRIVATE":"PRIVATE","layout":{"pane":{}}}]}"#.into(),
            "initial window",
        ),
        (
            split.to_string(),
            "Set `anchor` to a process address or a group with `first` and `second`",
        ),
        (
            r#"{"op":"session.create","id":"11111111111111111111111111111111","initial_windows":[{"name":"PRIVATE","argv":[]}]}"#.into(),
            ARGV,
        ),
    ])
}

#[test]
fn malformed_api_commands_explain_the_error_without_echoing_input() -> Result<()> {
    let host = Host::new();
    let version = host.version();
    let layouts = malformed_layouts()?;
    let commands = [
        (
            r#"["session.create","11111111111111111111111111111111","PRIVATE",[]]"#,
            "Expected a JSON object",
            ErrorCode::InvalidRequest,
            1,
        ),
        (
            "[1]",
            "Expected a JSON object",
            ErrorCode::InvalidRequest,
            1,
        ),
        (
            WINDOW_SPLIT,
            "Split ratio must be between 0.01 and 0.99",
            ErrorCode::InvalidRequest,
            1,
        ),
        (
            r#"{"op":"window.focus","PRIVATE":"PRIVATE"}"#,
            "`window`",
            ErrorCode::InvalidRequest,
            1,
        ),
        (
            r#"{"op":"window.focus"}"#,
            "Missing required field `window`",
            ErrorCode::InvalidRequest,
            1,
        ),
        (
            WINDOW_BUILD,
            "Split ratio must be between 0.01 and 0.99",
            ErrorCode::InvalidRequest,
            1,
        ),
        (
            r#"{"op":"PRIVATE"}"#,
            "method_not_found",
            ErrorCode::UnknownOperation,
            3,
        ),
        (
            r#"{"op":"window.focus","window":"PRIVATE"}"#,
            "bad_request",
            ErrorCode::InvalidRequest,
            1,
        ),
        (
            r#"{"op":"server.status","op":"PRIVATE"}"#,
            "`op`",
            ErrorCode::InvalidRequest,
            1,
        ),
    ];
    let layouts = layouts
        .iter()
        .map(|(request, detail)| (request.as_str(), *detail, ErrorCode::InvalidRequest, 1));
    for (request, detail, code, status) in commands.into_iter().chain(layouts) {
        for args in [&["api", "request"][..], &["peer", "api", "request"]] {
            let output = host
                .command()
                .args(args)
                .arg(request)
                .stdin(Stdio::null())
                .output()?;
            assert_eq!(output.status.code(), Some(status));
            assert_eq!(output.stdout, b"");
            let error = String::from_utf8(output.stderr)?;
            assert!(error.contains(detail), "{error}");
            assert!(!error.contains("PRIVATE"), "{error}");
        }

        let envelope = format!(
            r#"{{"protocol":{WORKSPACE_PROTOCOL},"epoch":"{}","command":{request}}}"#,
            version.epoch
        );
        for (tag, payload) in [(COMMAND, request), (CHECKED_COMMAND, &envelope)] {
            let mut stream = host.open(tag, payload.as_bytes());
            let (reply, bytes) = frame::read_frame(&mut stream)?;
            assert_eq!(reply, b'e');
            let rejection = Rejection::decode(&bytes)?;
            assert_eq!(rejection.code, code);
            let error = rejection.to_string();
            assert!(error.contains(detail), "{error}");
            assert!(!error.contains("PRIVATE"), "{error}");
            assert_eq!(
                stream.read_exact(&mut [0]).unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
    }

    assert_eq!(host.version(), version);
    Ok(())
}

#[test]
fn malformed_checked_envelopes_omit_input() -> Result<()> {
    let host = Host::new();
    let envelope = br#"{"protocol":"PRIVATE","epoch":"PRIVATE","command":{}}"#;
    let (tag, bytes) = frame::read_frame(&mut host.open(CHECKED_COMMAND, envelope))?;
    assert_eq!(tag, b'e');
    let rejection = Rejection::decode(&bytes)?;
    assert_eq!(rejection.code, ErrorCode::InvalidRequest);
    let error = rejection.to_string();
    assert!(error.contains("`protocol`"), "{error}");
    assert!(!error.contains("PRIVATE"), "{error}");

    Ok(())
}
