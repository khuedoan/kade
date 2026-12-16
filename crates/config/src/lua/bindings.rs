use super::{Error, Result};
use crate::lua;
use mlua::{Table, Value};
use std::collections::BTreeMap;

#[derive(Default)]
pub(crate) struct Shortcuts {
    pub(crate) show_hints: Option<bool>,
    pub(crate) bindings: Bindings,
    pub(crate) modes: BTreeMap<String, ModeOptions>,
}

pub(crate) type Bindings = BTreeMap<String, Option<String>>;

#[derive(Default)]
pub(crate) struct ModeOptions {
    pub(crate) bindings: Bindings,
    pub(crate) once: bool,
    pub(crate) exclusive: Option<bool>,
}

fn bindings(table: &Table) -> Result<Bindings> {
    lua::entries(table)?
        .into_iter()
        .map(|(name, value)| {
            let target = match value {
                Value::Boolean(false) => None,
                _ => Some(lua::string(&value)?),
            };
            Ok((name, target))
        })
        .collect()
}

impl Shortcuts {
    pub(crate) fn parse(input: &Table) -> Result<Self> {
        let mut settings = Self::default();
        for (name, value) in lua::entries(input)? {
            match name.as_str() {
                "show_hints" => settings.show_hints = Some(lua::boolean(&value)?),
                "bindings" => settings.bindings = bindings(lua::table(&value)?)?,
                "modes" => settings.modes = modes(lua::table(&value)?)?,
                _ => return Err(Error::UnknownField("shortcuts", name)),
            }
        }

        Ok(settings)
    }
}

fn modes(table: &Table) -> Result<BTreeMap<String, ModeOptions>> {
    lua::entries(table)?
        .into_iter()
        .map(|(name, value)| {
            let mode = ModeOptions::parse(lua::table(&value)?)?;
            Ok((name, mode))
        })
        .collect()
}

impl ModeOptions {
    fn parse(table: &Table) -> Result<Self> {
        let mut mode = Self::default();
        for (field, value) in lua::entries(table)? {
            match field.as_str() {
                "bindings" => mode.bindings = bindings(lua::table(&value)?)?,
                "once" => mode.once = lua::boolean(&value)?,
                "exclusive" => mode.exclusive = Some(lua::boolean(&value)?),
                _ => return Err(Error::UnknownField("shortcut mode", field)),
            }
        }

        Ok(mode)
    }
}

#[cfg(test)]
mod tests {
    use crate::Config;
    use crate::commands::Builtin;
    use crate::lua::Result;

    #[test]
    fn modes_keep_their_own_bindings_and_defaults() -> Result<()> {
        let mut config = Config::parse(
            r#"return { shortcuts = { modes = {
                edit = { bindings = { x = "block.close" }, once = true, exclusive = false },
                read = { bindings = { x = false } },
            } } }"#,
        )?;

        let keys = config.take_shortcuts(Builtin::parse, |_| unreachable!())?;
        let [edit, read] = keys.modes() else {
            panic!("expected two shortcut modes")
        };

        assert_eq!(edit.name, "edit");
        assert!(edit.once && !edit.exclusive);
        assert!(edit.bindings().eq([("x", Some("block.close"))]));

        assert_eq!(read.name, "read");
        assert!(!read.once && read.exclusive);
        assert!(read.bindings().eq([("x", None)]));

        Ok(())
    }

    #[test]
    fn unknown_mode_options_and_invalid_bindings_fail_at_load_time() {
        for invalid in [
            "once = 1",
            "exclusive = 'no'",
            "bad = false",
            "x = 'block.close'",
            "bindings = { x = true }",
        ] {
            let source =
                format!("return {{ shortcuts = {{ modes = {{ edit = {{ {invalid} }} }} }} }}");
            assert!(Config::parse(&source).is_err(), "accepted {invalid}");
        }
    }
}
