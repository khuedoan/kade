//! Decode the command codes and argument keys declared in Kade.sdef.

use super::Value;
use anyhow::{Context as _, Result, bail, ensure};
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
