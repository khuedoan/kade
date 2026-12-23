//! Decode the command codes and argument keys declared in Kade.sdef.

use super::Value;
use crate::platform::macos::local_directory::LocalDirectory;
use anyhow::{Context as _, Result, bail, ensure};
use kade_client::host::Host;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSDictionary, NSString, NSURL, ns_string};

type Arguments = NSDictionary<NSString, AnyObject>;

pub(super) enum Request {
    ListActions,
    ListMachines,
    CurrentMachine,
    CurrentSession,
    ListSessions(Option<String>),
    PerformAction(String),
    Change {
        machine: Option<String>,
        command: Change,
    },
}

pub(super) enum Change {
    ShowSession(String),
    NewSession {
        name: Option<String>,
        folder: Option<FolderArgument>,
        command: Option<String>,
    },
    RunCommand {
        session: Option<String>,
        folder: Option<FolderArgument>,
        command: String,
    },
}

pub(super) enum FolderArgument {
    Text(String),
    File(Retained<NSURL>),
}

impl Request {
    pub(super) fn decode(
        code: u32,
        direct: Option<Value>,
        args: Option<&Arguments>,
    ) -> Result<Self> {
        let text = |key| argument_text(args, key);
        let machine = || text(ns_string!("machine"));
        let folder = || {
            args.and_then(|args| args.objectForKey(ns_string!("folder")))
                .map(FolderArgument::try_from)
                .transpose()
        };
        let direct_text = || {
            direct
                .and_then(|value| value.downcast::<NSString>().ok())
                .map(|text| text.to_string())
                .context("Expected text")
        };
        Ok(match &code.to_be_bytes() {
            b"Acts" => Self::ListActions,
            b"Mach" => Self::ListMachines,
            b"CurM" => Self::CurrentMachine,
            b"CurS" => Self::CurrentSession,
            b"Sess" => Self::ListSessions(machine()?),
            b"Perf" => Self::PerformAction(direct_text()?),
            b"Show" => Self::Change {
                machine: machine()?,
                command: Change::ShowSession(direct_text()?),
            },
            b"NewS" => Self::Change {
                machine: machine()?,
                command: Change::NewSession {
                    name: text(ns_string!("sessionName"))?,
                    folder: folder()?,
                    command: text(ns_string!("command"))?,
                },
            },
            b"RunC" => Self::Change {
                machine: machine()?,
                command: Change::RunCommand {
                    session: text(ns_string!("session"))?,
                    folder: folder()?,
                    command: direct_text()?,
                },
            },
            _ => bail!("Unsupported Kade command"),
        })
    }
}

fn argument_text(args: Option<&Arguments>, key: &NSString) -> Result<Option<String>> {
    args.and_then(|args| args.objectForKey(key))
        .map(|value| {
            value
                .downcast::<NSString>()
                .map(|text| text.to_string())
                .map_err(|_| anyhow::anyhow!("Expected text for {key}"))
        })
        .transpose()
}

impl TryFrom<Value> for FolderArgument {
    type Error = anyhow::Error;

    fn try_from(value: Value) -> Result<Self> {
        match value.downcast::<NSString>() {
            Ok(text) => Ok(Self::Text(text.to_string())),
            Err(value) => value
                .downcast::<NSURL>()
                .map(Self::File)
                .map_err(|_| anyhow::anyhow!("Expected folder path text or a local file URL")),
        }
    }
}

impl FolderArgument {
    pub(super) fn into_path(self, host: &Host) -> Result<String> {
        match (host.is_remote(), self) {
            (false, Self::Text(text)) => {
                LocalDirectory::from_text(text).map(LocalDirectory::into_path)
            }
            (false, Self::File(url)) => {
                LocalDirectory::from_url(&url).map(LocalDirectory::into_path)
            }
            (true, Self::Text(text)) => {
                ensure!(!text.contains('\0'), "The folder path contains a NUL byte");
                Ok(text)
            }
            (true, Self::File(_)) => bail!("Use absolute path text for a remote folder"),
        }
    }
}
