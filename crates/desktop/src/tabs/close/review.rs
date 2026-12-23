use super::CloseRequest;
use crate::hosts::HostViewId;
use gpui::prelude::*;
use gpui::{
    App, Context, Div, ElementId, FocusHandle, FontWeight, KeyDownEvent, Role, ScrollHandle,
    SharedString, Stateful, Window, div, px, rgb, rgba,
};
use kade_protocol::{ProcessRef, WindowId};

struct CloseSelection {
    owner: HostViewId,
    request: CloseRequest,
}

pub(crate) struct CloseReview {
    selection: CloseSelection,
    label: String,
    programs: Vec<Program>,
    cancel: FocusHandle,
    confirm: FocusHandle,
    scroll: ScrollHandle,
}

struct Program {
    name: String,
    pane: Option<(PaneLink, FocusHandle)>,
}

#[derive(Clone, Copy)]
struct PaneLink {
    tab: WindowId,
    process: ProcessRef,
}

#[derive(Clone, Copy)]
enum Choice {
    Cancel,
    Confirm,
    GoTo(PaneLink),
}
