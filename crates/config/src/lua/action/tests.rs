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
