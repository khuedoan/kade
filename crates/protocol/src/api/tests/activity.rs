use crate::api::activity::{ActivityDecoder, ActivityUpdate};
use crate::api::window::MAX_HOSTED_TERMINALS;
use anyhow::Result;
use serde_json::json;

#[test]
fn activity_reports_are_bounded_distinct_and_complete() -> Result<()> {
    let row = |i| {
        serde_json::to_vec(&json!({
            "pane": format!("p{i}"), "title": "Shell", "activity": "done", "summary": "",
            "address": {"boot": "1".repeat(32), "block": format!("{:032x}", i+1), "process": format!("{:032x}", i+1)}
        }))
    };

    let mut decoder = ActivityDecoder::default();
    assert!(decoder.receive(b'h', &[])?.is_none());
    for i in 0..MAX_HOSTED_TERMINALS {
        assert!(decoder.receive(b'a', &row(i)?)?.is_none());
        decoder.receive(b'a', &row(i)?).unwrap_err();
    }
    decoder.receive(b'h', &[]).unwrap_err();
    decoder
        .receive(b'a', &row(MAX_HOSTED_TERMINALS)?)
        .unwrap_err();

    for expected in [MAX_HOSTED_TERMINALS, 0] {
        assert!(matches!(decoder.receive(b'x', &[])?,
            Some(ActivityUpdate::Report(rows)) if rows.len() == expected));
    }
    Ok(())
}

#[test]
fn notices_cannot_inject_controls_or_interrupt_an_activity_report() -> Result<()> {
    use crate::api::activity::HostNotice;
    use crate::terminal::{Address, TerminalNotice};
    let mut event = HostNotice {
        pane: "main".into(),
        address: Address::decode(&[2; 48])?,
        notice: TerminalNotice::from_text("Build", "Done").unwrap(),
    };
    let mut decoder = ActivityDecoder::default();
    let bytes = serde_json::to_vec(&event)?;
    assert!(
        matches!(decoder.receive(b'n', &bytes)?, Some(ActivityUpdate::Notice(got)) if got == event)
    );
    event.notice.title = Some("bad\nname".into());
    decoder
        .receive(b'n', &serde_json::to_vec(&event)?)
        .unwrap_err();
    let mut row = json!({"pane":"main","title":"Shell","activity":"done","summary":""});
    decoder
        .receive(b'a', &serde_json::to_vec(&row)?)
        .unwrap_err();
    row["address"] = json!(event.address);
    decoder.receive(b'a', &serde_json::to_vec(&row)?)?;
    decoder.receive(b'n', &bytes).unwrap_err();
    Ok(())
}

#[test]
fn metadata_commits_together_and_rejects_invalid_rows() -> Result<()> {
    use crate::terminal::Address;
    let row = json!({"address": Address::decode(&[7; 48])?, "title": "nvim", "directory": "/src", "ports": [80, 8080]});
    let mut decoder = ActivityDecoder::default();
    let bytes = serde_json::to_vec(&row)?;
    assert!(decoder.receive(b'm', &bytes)?.is_none());
    decoder.receive(b'm', &bytes).unwrap_err();
    decoder.receive(b'x', &[]).unwrap_err();
    decoder.receive(b'z', &[]).unwrap_err();
    let wrong = json!({"epoch":"8".repeat(32), "revision":1});
    decoder
        .receive(b'z', &serde_json::to_vec(&wrong)?)
        .unwrap_err();
    let commit = json!({"epoch":row["address"]["boot"], "revision":2});
    let Some(ActivityUpdate::Metadata(report)) =
        decoder.receive(b'z', &serde_json::to_vec(&commit)?)?
    else {
        panic!("expected metadata");
    };
    assert_eq!(report.terminals.len(), 1);
    assert_eq!(report.version.revision, 2);

    for invalid in [
        json!({"ports":[0]}),
        json!({"ports":[80,80]}),
        json!({"ports":[8080,80]}),
        json!({"progress":{"state":"running","percent":101}}),
        json!({"foreground":{"pid":5,"start":1,"name":"/usr/bin/sh"}}),
        json!({"foreground":{"pid":0,"start":1,"name":"sh"}}),
        json!({"exit_code":1}),
    ] {
        let mut bad = row.clone();
        bad.as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        decoder
            .receive(b'm', &serde_json::to_vec(&bad)?)
            .unwrap_err();
    }
    for (key, invalid) in [
        ("title", "a\nb"),
        ("directory", "relative"),
        ("directory", "/a\r"),
    ] {
        let mut bad = row.clone();
        bad[key] = json!(invalid);
        decoder
            .receive(b'm', &serde_json::to_vec(&bad)?)
            .unwrap_err();
    }
    Ok(())
}
