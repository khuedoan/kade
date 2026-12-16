use crate::lua::Result;
use crate::panel::Content;
use crate::{ActionContext, Config, Effect, Error, MAX_SOURCE_BYTES};
use std::collections::BTreeMap;
use std::iter::repeat_n;

const CONTEXT: ActionContext<'static> = ActionContext {
    pane: Some("main"),
    host: None,
};

#[test]
fn source_and_heap_are_bounded_independently() {
    let mut source = String::from("return {}");
    source.extend(repeat_n(' ', MAX_SOURCE_BYTES - source.len()));
    Config::parse(&source).unwrap();
    source.push(' ');
    assert!(matches!(Config::parse(&source), Err(Error::SourceLimit)));
    assert!(matches!(
        Config::parse(
            r"
            local a, x = {}, 'x'
            for n = 1, 13 do x = x .. x end
            for n = 1, 2048 do a[n] = x .. n end
            return {}
        "
        ),
        Err(Error::Lua(mlua::Error::MemoryError(_)))
    ));
}

#[test]
fn configuration_has_no_host_or_process_apis() -> Result<()> {
    Config::parse(
        r"
        assert(io == nil and os == nil and debug == nil)
        assert(require == nil and package == nil)
        assert(loadfile == nil and dofile == nil and kade == nil)
        assert(load == nil and coroutine == nil and collectgarbage == nil)
        assert(setmetatable == nil and getmetatable == nil)
        assert(pcall == nil and xpcall == nil)
        assert(table.move == nil and string.dump == nil)
        assert(('').find == nil and ('').rep == nil)
        assert(('a'):upper() == 'A' and table.concat({'a', 'b'}) == 'ab')
        return {}
    ",
    )?;
    Ok(())
}

#[test]
fn evaluation_and_each_callback_have_separate_budgets() -> Result<()> {
    let loop_error = Config::parse("while true do end")
        .err()
        .expect("budget stopped evaluation");
    assert!(
        matches!(loop_error, Error::Lua(mlua::Error::RuntimeError(_))),
        "{loop_error:?}"
    );
    let config = Config::parse(
        r"
        local count = 0
        return {
            actions = {
                Loop = function() while true do end end,
                Count = function(ctx)
                    count = count + 1
                    return {send = ctx.pane .. count}
                end
            },
            panels = {
                Busy = {render = function() while true do end end}
            }
        }
    ",
    )?;
    for n in 1..=2 {
        config
            .run_action("Loop", CONTEXT, BTreeMap::new())
            .unwrap_err();
        config.render_panel("Busy", "local", []).unwrap_err();
        assert_eq!(
            config.run_action("Count", CONTEXT, BTreeMap::new())?,
            Some(Effect::Send(format!("main{n}").into_bytes()))
        );
    }
    Ok(())
}

#[test]
fn callbacks_keep_only_their_own_globals() -> Result<()> {
    let source = r"
        return {
            actions = {
                First = function()
                    assert(io == nil and kade == nil)
                    calls = (calls or 0) + 1
                    return {send = tostring(calls)}
                end
            },
            panels = {
                Count = { render = function()
                    return { {type = 'text', text = tostring(calls)} }
                end }
            }
        }
    ";
    let first = Config::parse(source)?;
    let second = Config::parse(source)?;
    for (cfg, expected) in [(&first, b'1'), (&first, b'2'), (&second, b'1')] {
        assert_eq!(
            cfg.run_action("First", CONTEXT, BTreeMap::new())?,
            Some(Effect::Send(vec![expected]))
        );
        let rows = cfg.render_panel("Count", "local", [])?;
        assert!(matches!(&rows[0].content, Content::Text(text) if text.as_bytes() == [expected]));
    }
    Ok(())
}

#[test]
fn script_bytecode_is_not_configuration() {
    assert!(Config::parse("\x1bLua").is_err());
}
