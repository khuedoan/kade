use std::collections::BTreeMap;

use super::{Error, Result};

use crate::{ActionContext, Argument, Config, Effect};

fn arguments<const N: usize>(values: [(&str, &str); N]) -> BTreeMap<String, Argument> {
    values
        .into_iter()
        .map(|(k, v)| (k.to_owned(), Argument::Text(v.to_owned())))
        .collect()
}

const CONTEXT: ActionContext<'static> = ActionContext {
    pane: Some("main"),
    host: None,
};

#[test]
fn prompts_follow_parameter_names_with_confirmation_last() -> Result<()> {
    let config = Config::parse(
        r#"return { actions = { Publish = {
            args = {
                version = { type = "integer" },
                hidden = { type = "string", default = "ready" },
                author = { type = "string", prompt = "Author name" },
            },
            confirm = "Proceed?",
            run = function() end,
        } } }"#,
    )?;

    let labels: Vec<_> = config
        .prompts("Publish")
        .iter()
        .map(crate::Prompt::label)
        .collect();
    assert_eq!(labels, ["Author name", "version", "Proceed?"]);
    Ok(())
}

#[test]
fn actions_return_at_most_one_validated_effect() -> Result<()> {
    let run = |output: &str| -> Result<_> {
        let config = Config::parse(&format!(
            "return {{ actions = {{ test = function() return {output} end }} }}"
        ))?;
        config.run_action("test", CONTEXT, BTreeMap::new())
    };

    assert_eq!(run("nil")?, None);
    assert_eq!(run("{}")?, None);
    assert_eq!(
        run("{ command = 'window.new' }")?,
        Some(Effect::Command("window.new".into()))
    );

    for invalid in [
        "{ typo = 'x' }",
        "{ send = 1 }",
        "{ send = 'x', command = 'window.new' }",
    ] {
        assert!(run(invalid).is_err(), "accepted {invalid}");
    }

    for size in [65_536, 65_537] {
        let output = format!("{{ send = '{}' }}", "a".repeat(size));
        assert_eq!(run(&output).is_ok(), size == 65_536);
    }

    Ok(())
}

#[test]
fn defaults_apply_to_shortcuts_and_survive_overrides() -> Result<()> {
    let config = Config::parse(
        r#"
        return { actions = { example = {
            args = {
                text = { type = "string", default = "abc" },
                count = { type = "integer", default = 4 },
                submit = { type = "boolean", default = true },
            },
            run = function(ctx)
                local a = ctx.args
                assert(type(a.text) == "string" and type(a.count) == "number")
                assert(type(a.submit) == "boolean")
                return { send = a.text .. (a.count + 1) .. (a.submit and "\r" or "") }
            end,
        } } }
    "#,
    )?;

    let overrides = arguments([("text", "000"), ("count", "-3"), ("submit", "false")]);
    assert_eq!(
        config.run_action("example", CONTEXT, overrides)?,
        Some(Effect::Send(b"000-2".to_vec()))
    );

    assert_eq!(
        config.run_action("example", CONTEXT, BTreeMap::new())?,
        Some(Effect::Send(b"abc5\r".to_vec()))
    );

    Ok(())
}

#[test]
fn rejects_invalid_arguments_before_running_the_function() -> Result<()> {
    let config = Config::parse(
        r#"
        return { actions = { example = {
            args = {
                count = { type = "integer" },
                submit = { type = "boolean", default = false },
            },
            run = function(ctx) error("unexpected call") end,
        } } }
    "#,
    )?;

    let run = |args| config.run_action("example", CONTEXT, args);
    assert!(matches!(run(BTreeMap::new()),Err(Error::Argument(_, name)) if name=="count"));
    assert!(
        matches!(run(arguments([("typo","3")])),Err(Error::Unknown("argument", name)) if name=="typo")
    );
    for number in ["1.2", "9223372036854775808"] {
        assert!(
            matches!(run(arguments([("count",number)])),Err(Error::IntegerArgument(name,_)) if name=="count")
        );
    }
    assert!(
        matches!(run(arguments([("count","1"),("submit","yes")])), Err(Error::BooleanArgument(name,_)) if name=="submit")
    );

    Ok(())
}

fn argument(spec: &str) -> Result<Config> {
    Config::parse(&format!(
        "return {{ actions = {{ demo = {{ args = {{ {spec} }}, run = function() end }} }} }}"
    ))
}

#[test]
fn visible_prompt_fields_reject_line_breaks_and_direction_changes() -> Result<()> {
    for separator in ['\n', '\u{2028}', '\u{202e}', '\u{2066}'] {
        for field in ["prompt", "placeholder", "confirm", "value", "default"] {
            let choices = if field == "value" {
                "choices={'x'},"
            } else {
                ""
            };
            let prompt = if field == "default" {
                "prompt='Text',"
            } else {
                ""
            };

            let text = format!("one{separator}two").replace('\n', "\\n");
            let spec = format!("arg = {{type='string', {choices}{prompt}{field}='{text}'}}");
            assert!(argument(&spec).is_err(), "{field} accepted {separator:?}");
        }
    }

    assert!(argument(r#"["first\nsecond"] = {type="string"}"#).is_err());
    argument(r#"arg = {type="string", default="first\nsecond"}"#)?;

    Ok(())
}

#[test]
fn picker_filters_and_field_defaults_have_the_same_byte_limit() -> Result<()> {
    for spec in ["choices={'x'}, value", "prompt='Text', default"] {
        let field = |n| format!("arg = {{type='string', {spec}='{}'}}", "é".repeat(n));
        argument(&field(512))?;
        assert!(argument(&field(513)).is_err());
    }

    Ok(())
}

#[test]
fn choices_are_checked_for_direct_calls_as_well_as_prompts() -> Result<()> {
    let config = Config::parse(
        r#"return { actions = { demo = {
            args = { kind = { type = "string", default = "b", choices = {"a","b"} } },
            run = function(ctx) return {send = ctx.args.kind} end,
        } } }"#,
    )?;

    assert!(matches!(
        config.prompts("demo"),
        [crate::Prompt::Choice { selected: 1, .. }]
    ));
    assert_eq!(
        config.run_action("demo", CONTEXT, BTreeMap::new())?,
        Some(Effect::Send(b"b".to_vec()))
    );

    let error = config
        .run_action("demo", CONTEXT, arguments([("kind", "missing")]))
        .unwrap_err();
    assert!(matches!(error,Error::Argument(_, name) if name=="kind"));

    Ok(())
}

#[test]
fn rejects_invalid_action_declarations() {
    for spec in [
        "args = {}",
        "run = 1",
        "run = function() end, typo = 1",
        "run = function() end, confirm = false",
        "run = function() end, args = { x = { type = 'string', prompt = ' ' } }",
        "run = function() end, args = { x = { type = 'string', choices = {} } }",
        "run = function() end, args = { x = { type = 'string', choices = {'a','a'} } }",
        "run = function() end, args = { x = { type = 'string', choices = {[2]='a'} } }",
        "run = function() end, args = { x = { type = 'string', choices = {'a'}, default = 'b' } }",
        "run = function() end, args = { x = { type = 'integer', choices = {'a'} } }",
        "run = function() end, args = { x = { type = 'time' } }",
        "run = function() end, args = { x = { type = 'integer', default = '5' } }",
        "run = function() end, args = { x = { type = 'boolean', typo = true } }",
    ] {
        let source = format!("return {{ actions = {{ example = {{ {spec} }} }} }}");
        assert!(Config::parse(&source).is_err(), "{spec}");
    }
}

#[test]
fn lean_picker_selections() -> Result<()> {
    use kade_protocol::api::client::prompt::{ClientPrompt, PromptAnswer};

    let config = Config::parse(
        r#"return { actions = { test = {
            args = { checks = { type = "string", multiple = true, choices = {"web","cli","docs"} } },
            run = function(ctx)
                local ids = ctx.args.checks
                local result = "selected"
                for i = 1, #ids do result = result .. " " .. ids[i] end
                return {send = result}
            end,
        } } }"#,
    )?;

    let [crate::Prompt::Choice { pick, .. }] = config.prompts("test") else {
        unreachable!()
    };

    let prompt = ClientPrompt::Pick(pick.as_ref().clone());
    prompt.validate()?;

    let cases = include_str!("../../../tests/fixtures/picker.tsv");
    assert_eq!(cases.lines().count(), 85);

    for line in cases.lines() {
        let (names, accepted) = line.split_once('\t').unwrap();
        let accepted = accepted.parse::<bool>().unwrap();
        let ids: Vec<_> = names.split_whitespace().map(str::to_owned).collect();
        assert_eq!(
            prompt.accepts(&PromptAnswer::Multiple(ids.clone())),
            accepted,
            "{line}"
        );

        let args = BTreeMap::from([("checks".into(), Argument::Selection(ids))]);
        let result = config.run_action("test", CONTEXT, args);
        if accepted {
            let expected = format!("selected {names}").trim_end().as_bytes().to_vec();
            assert_eq!(result?, Some(Effect::Send(expected)), "{line}");
        } else {
            assert!(
                matches!(result, Err(Error::Argument(_, name)) if name=="checks"),
                "{line}"
            );
        }
    }

    Ok(())
}
