use super::{check_list, external};
use crate::copy::{Files, PathOptions, Selection, SourceFlags, WriteFlags};
use kade_client::files::{CopyEvent, MAX_BATCH_ITEMS};
use mlua::{Function, Lua, Result, Table, Value};
use tokio::sync::oneshot;

fn paths(value: Value) -> Result<Vec<String>> {
    match value {
        Value::String(path) => Ok(vec![path.to_str()?.to_owned()]),
        Value::Table(items) => {
            check_list(&items, MAX_BATCH_ITEMS)?;
            items
                .sequence_values::<Value>()
                .map(|entry| match entry? {
                    Value::String(path) => Ok(path.to_str()?.to_owned()),
                    _ => Err(external("Expected a file path")),
                })
                .collect()
        }
        _ => Err(external("Expected a file path or a list of paths")),
    }
}

fn progress(callback: &Function, index: usize, done: u64, total: u64) -> Result<()> {
    match callback.call::<Value>((index + 1, done, total))? {
        Value::Nil | Value::Boolean(true) => Ok(()),
        Value::Boolean(false) => Err(external("Copy canceled")),
        _ => Err(external("Return false to cancel or true to continue")),
    }
}

pub(super) fn copy(
    lua: &Lua,
    (source, destination, options): (Value, String, Option<Table>),
) -> Result<Table> {
    let mut files = Files {
        source: paths(source)?,
        destination,
        recursive: false,
        write: WriteFlags::default(),
        paths: PathOptions::default(),
        source_flags: SourceFlags::default(),
        no_target_directory: false,
        block: None,
    };
    let mut callback = None;
    if let Some(options) = options {
        for pair in options.pairs::<String, Value>() {
            let (key, value) = pair?;
            match (key.as_str(), value) {
                ("recursive", Value::Boolean(value)) => files.recursive = value,
                ("replace", Value::Boolean(value)) => files.write.replace = value,
                ("refresh", Value::Boolean(value)) => files.write.refresh = value,
                ("preserve_mode", Value::Boolean(value)) => files.write.preserve_mode = value,
                ("literal", Value::Boolean(value)) => files.source_flags.literal = value,
                ("wildcard", Value::Boolean(value)) => files.source_flags.wildcard = value,
                ("no_target_directory", Value::Boolean(value)) => files.no_target_directory = value,
                ("progress", Value::Function(value)) => callback = Some(value),
                ("block", Value::String(id)) => {
                    files.block = Some(id.to_str()?.parse().map_err(external)?);
                }
                _ => return Err(external(format!("Invalid copy option: {key}"))),
            }
        }
    }

    let (stop, canceled) = oneshot::channel();
    let mut stop = Some(stop);
    let mut failure = None;
    let destination = super::host(lua).clone();
    let result = files.transfer(
        Selection::Lua(&destination),
        |event| {
            if let CopyEvent::Progress {
                index, done, total, ..
            } = event
                && let Some(callback) = &callback
                && failure.is_none()
                && let Err(error) = progress(callback, index, done, total)
            {
                failure = Some(error);
                if let Some(stop) = stop.take() {
                    stop.send(()).unwrap_or(());
                }
            }
        },
        || Ok(async { canceled.await.unwrap_or(()) }),
    );
    let result = failure.map_or_else(
        || result.map_err(|error| external(format!("{error:#}"))),
        Err,
    );
    lua.create_sequence_from(result?.iter().map(|path| path.display().to_string()))
}
