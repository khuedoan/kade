use super::{Choice, ClientPrompt, Field, MAX_INPUT_BYTES, Pick, PromptAnswer, PromptError};
use anyhow::Result;

#[test]
fn prompts_and_replies_have_bounded_single_line_text() {
    for label in [" ", "a\nb", "\u{202e}spoof", &"é".repeat(65)] {
        assert_eq!(
            ClientPrompt::Input {
                label: label.into()
            }
            .validate(),
            Err(PromptError::Prompt)
        );
    }

    assert!(super::valid_input(&"é".repeat(512)));
    assert!(!super::valid_input(&"é".repeat(513)));
    assert!(!super::valid_input("\r"));
}

#[test]
fn field_and_picker_keep_input_and_submit_text_separate() -> Result<()> {
    for wire in [
        concat!(
            r#"{"kind":"field","title":"Open","placeholder":"Name","#,
            r#""value":"","confirm":"Select","timeout":7}"#
        ),
        concat!(
            r#"{"kind":"pick","title":"Open","items":["Work"],"#,
            r#""multiple":false,"allow_other":false,"placeholder":"Name","#,
            r#""value":"","confirm":"Select","timeout":7}"#
        ),
    ] {
        let prompt: ClientPrompt = serde_json::from_str(wire)?;
        prompt.validate()?;
        assert_eq!(prompt.timeout(), 7);
        assert_eq!(serde_json::to_string(&prompt)?, wire);

        let mut fields = serde_json::to_value(prompt)?;
        fields["value"] = "é".repeat(MAX_INPUT_BYTES / 2).into();
        serde_json::from_value::<ClientPrompt>(fields.clone())?.validate()?;

        for name in ["title", "placeholder", "confirm"] {
            let mut invalid = fields.clone();
            invalid[name] = "".into();
            let prompt: ClientPrompt = serde_json::from_value(invalid)?;
            prompt.validate().expect_err("Blank label");
        }
    }
    Ok(())
}

#[test]
fn the_rich_picker_does_not_relax_the_simple_choice_limits() -> Result<()> {
    let label = "é".repeat(128);
    let field = ClientPrompt::Field(Field {
        title: label.clone(),
        ..Field::default()
    });
    field.validate()?;
    assert_eq!(field.timeout(), 120);

    let choose = ClientPrompt::Choose {
        label: "Target".into(),
        choices: vec![label],
    };
    choose
        .validate()
        .expect_err("Simple choices have a 128-byte limit");
    Ok(())
}

#[test]
fn a_picker_checks_its_own_initial_state() {
    let mut pick = Pick {
        title: "Target".into(),
        items: vec![Choice::Plain("Linux".into())],
        ..Pick::default()
    };

    for (timeout, valid) in [(0, false), (1, true), (3600, true), (3601, false)] {
        pick.timeout = Some(timeout);
        assert_eq!(pick.validate().is_ok(), valid);
        assert_eq!(ClientPrompt::Pick(pick.clone()).validate().is_ok(), valid);
    }

    pick.timeout = None;
    pick.value = Some("one\ntwo".into());
    assert!(pick.validate().is_err());
}

#[test]
fn replies_must_match_the_question() {
    let choose = |choices: Vec<String>| ClientPrompt::Choose {
        label: "Target".into(),
        choices,
    };
    assert!(choose(vec![]).validate().is_err());
    assert!(choose(vec!["A".into(), " A".into()]).validate().is_err());

    let question = choose(vec!["Linux".into()]);
    assert!(question.accepts(&PromptAnswer::Text("Linux".into())));
    assert!(!question.accepts(&PromptAnswer::Text("Other".into())));
    assert!(!question.accepts(&PromptAnswer::Confirm(false)));
}

#[test]
fn picker_rows_keep_their_wire_icons_and_selection_order() -> Result<()> {
    let mut pick: Pick = serde_json::from_str(
        r#"{"title":"Tools","items":[{"id":"open","icon":"gear","selected":true},"close"]}"#,
    )?;
    pick.validate().expect_err("Preselection needs multiple");
    pick.multiple = true;
    pick.validate()?;

    assert!(pick.accepts_selection(&["open".into(), "close".into()]));
    assert!(!pick.accepts_selection(&["close".into(), "open".into()]));
    assert!(!pick.accepts_selection(&["open".into(), "open".into()]));

    let invalid = serde_json::from_str(r#"{"id":"run","icon":"missing-icon"}"#)?;
    pick.items.push(invalid);
    pick.validate().expect_err("Unknown picker icon");
    Ok(())
}
