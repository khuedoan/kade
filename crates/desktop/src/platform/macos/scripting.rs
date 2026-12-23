//! Dispatch native Apple events on GPUI's main thread.

mod project;
mod request;
use self::request::{Change, FolderArgument, Request};
use super::front_window;
use anyhow::{Context as _, Result, ensure};
use async_channel::Receiver;
use gpui::{App, AppContext as _, AsyncApp, Context, Window};
use kade_protocol::api::session::SessionView;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{ClassType as _, MainThreadOnly, Message as _, define_class};

type Value = Retained<AnyObject>;

enum Reply {
    Ready(Option<Value>),
    Session(Receiver<Result<SessionView, String>>, Machine),
}

struct Machine {
    id: String,
    name: String,
}

pub(super) struct ShortcutScript(ShortcutRequest);

enum ShortcutRequest {
    Sessions { only_current: bool },
    Command(Request),
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Active,
    Query(Option<&'a str>),
    Control(Option<&'a str>),
}
