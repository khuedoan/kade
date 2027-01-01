use super::Device;
use crate::fixture;
use anyhow::{Result, ensure};
use kade_client::api::request_id;
use kade_protocol::api::block::TerminalBinding;
use serde_json::json;

fn capture(device: &Device<'_>, job: &TerminalBinding, format: &str) -> Result<String> {
    let mut reply =
        device.api(&json!({"op":"terminal.capture","terminal": job.process, "format":format}))?;
    let bytes: Vec<u8> = serde_json::from_value(reply["output"].take())?;
    Ok(String::from_utf8(bytes)?)
}

fn finish(
    writer: &Device<'_>,
    reader: &Device<'_>,
    job: &TerminalBinding,
    code: i32,
) -> Result<()> {
    let terminal = job.process;
    writer.api(&json!({"op":"block.event","process":terminal,"event":{"text":"done\r"}}))?;
    let status = reader.api(
        &json!({"op":"server.wait","target":{"kind":"terminal","terminal":terminal},"timeout_ms":10000}),
    )?;
    ensure!(status["code"] == code, "Wrong exit status {status}");
    Ok(())
}

pub(super) fn check(desk: &Device<'_>, laptop: &Device<'_>) -> Result<()> {
    let script = r#"printf '\033[31m%s in %s\033[0m\n' "$LABEL" "$PWD"; read answer; exit 17"#;
    let mut job = desk.api(
        &json!({"op":"terminal.run","request_id":request_id(),"argv":["/bin/sh","-c",script],
        "cwd":"/tmp","options":{"env":{"LABEL":"release"}},"wait":false}),
    )?;
    let job: TerminalBinding = serde_json::from_value(job["records"][0].take())?;
    let marker = "release in /tmp";
    fixture::until("colored job output", || {
        Ok(capture(laptop, &job, "text")?.trim() == marker)
    })?;
    let vt = capture(laptop, &job, "vt")?;
    ensure!(
        ["31", "38;5;1"]
            .iter()
            .any(|color| vt.contains(&format!("\x1b[{color}m{marker}")))
    );
    let html = capture(laptop, &job, "html")?;
    ensure!(
        html.split_once(">release in /tmp</")
            .is_some_and(|(before, _)| before
                .rsplit_once('<')
                .is_some_and(|(_, style)| style.contains("color:")))
    );
    finish(laptop, laptop, &job, 17)?;
    ensure!(capture(desk, &job, "text")?.contains(marker));

    let mut build = desk.api(
        &json!({"op":"terminal.run","request_id":request_id(),"wait":false,"cwd":"/tmp",
        "argv":["/bin/sh","-c","seq -w 1 10000; echo BUILD-DONE; read answer; exit 31"]}),
    )?;
    let build: TerminalBinding = serde_json::from_value(build["records"][0].take())?;
    fixture::until("build log", || {
        Ok(capture(desk, &build, "text")?.contains("BUILD-DONE"))
    })?;
    let log = capture(laptop, &build, "text")?;
    let mut lines = log.lines();
    for line in 1..=10_000 {
        let expected = format!("{line:05}");
        ensure!(
            lines.next() == Some(expected.as_str()),
            "Missing build log line {line}"
        );
    }
    ensure!(lines.next() == Some("BUILD-DONE") && lines.next().is_none());
    finish(laptop, desk, &build, 31)
}
