//! Plan edits to agent settings. Keep unrelated hooks and user formatting on a no-op.

use super::{Change, Edit};
use anyhow::{Context as _, Result};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

struct Entry<'config> {
    event: &'static str,
    current: &'config Value,
}

impl Entry<'_> {
    fn install(&self, hooks: &mut Map<String, Value>) -> Result<bool> {
        let list = hooks
            .entry(self.event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .with_context(|| format!("Expected a {} array", self.event))?;

        let before = list.len();
        let mut found = false;
        list.retain(|item| {
            if item != self.current {
                return true;
            }
            let first = !found;
            found = true;
            first
        });
        if !found {
            list.push(self.current.clone());
        }
        Ok(before != list.len())
    }

    fn remove(&self, hooks: &mut Map<String, Value>) -> bool {
        let Some(list) = hooks.get_mut(self.event).and_then(Value::as_array_mut) else {
            return false;
        };

        let before = list.len();
        list.retain(|item| item != self.current);
        if list.len() == before {
            return false;
        }

        if list.is_empty() {
            hooks.remove(self.event);
        }

        true
    }
}

fn command(body: &str) -> Value {
    let guard = r#"if [ -n "$KADE_BLOCK" ] && [ -S "$KADE_SOCKET" ]; then"#;
    let command = format!("{guard} {body}; fi");
    json!({"hooks": [{"type": "command", "command": command}]})
}

pub(super) fn session(path: PathBuf, change: Change, body: &str) -> Result<Edit> {
    let command = command(body);
    let entries = ["SessionStart", "Stop"].map(|event| Entry {
        event,
        current: &command,
    });
    edit(path, change, &entries)
}

fn update(root: &mut Map<String, Value>, change: Change, entries: &[Entry<'_>]) -> Result<bool> {
    let mut changed = false;
    match change {
        Change::Setup => {
            let hooks = root
                .entry("hooks")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .context("Expected a hooks object")?;

            for entry in entries {
                changed |= entry.install(hooks)?;
            }
        }
        Change::Remove => {
            let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else {
                return Ok(false);
            };

            for entry in entries {
                changed |= entry.remove(hooks);
            }

            if changed && hooks.is_empty() {
                root.remove("hooks");
            }
        }
    }

    Ok(changed)
}

fn edit(path: PathBuf, change: Change, entries: &[Entry<'_>]) -> Result<Edit> {
    let before = super::read(&path)?;
    let mut settings: Value = match &before {
        Some(text) => serde_json::from_str(text)
            .with_context(|| format!("Invalid JSON in {}", path.display()))?,
        None => json!({}),
    };
    let root = settings
        .as_object_mut()
        .context("Expected a settings object")?;

    let after = if !update(root, change, entries)? {
        before.clone()
    } else if root.is_empty() {
        None
    } else {
        Some(format!("{}\n", serde_json::to_string_pretty(root)?))
    };

    Ok(Edit {
        path,
        before,
        after,
    })
}
