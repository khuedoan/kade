//! What must be visible when each interaction starts and when it finishes.

mod builtins;
mod gestures;

use kade_config::commands::Builtin;
use serde::{Deserialize, Serialize};

pub(crate) use gestures::Gesture;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Command(Builtin),
    Direct(Gesture),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Route {
    Binding,
    Shortcut(&'static str),
    Palette,
    PaneMenu,
    TabMenu,
    MenuBar,
    Toolbar,
    PaneRail,
    Keyboard,
    Composition,
    Pointer,
    Touch,
    Drag,
    Accessibility,
    Window,
}

#[derive(Debug, Serialize)]
pub(crate) struct Case {
    #[serde(skip)]
    pub(crate) action: Action,
    pub(crate) id: String,
    pub(crate) name: &'static str,
    pub(crate) route: Route,
    pub(crate) contract: Contract,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub(crate) struct Contract {
    pub(crate) setup: &'static str,
    pub(crate) response: Response,
    pub(crate) motion: Motion,
    pub(crate) fixed: &'static [Region],
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Response {
    Local {
        first: Change,
    },
    Request {
        first: Change,
        reply: Change,
    },
    NoLocalPaint {
        reason: Reason,
        reply: Option<Change>,
    },
}

#[derive(Clone, Copy, Debug, Serialize)]
pub(crate) struct Change {
    pub(crate) region: Region,
    pub(crate) effect: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reason {
    ClipboardWrite,
    FutureSplitPreference,
    ProgramControlsEcho,
    PrivateInput,
    KeyRelease,
    CancelledScroll,
    OffAxisDrag,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Motion {
    Stationary,
    Layout,
    Scroll,
    Drag,
    Animation,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Region {
    Window,
    WindowControls,
    Sidebar,
    SidebarTools,
    Tabs,
    Session,
    Activity,
    Palette,
    Notice,
    Preview,
    Overview,
    Find,
    Grid,
    Header,
    Divider,
    Float,
    Terminal,
    Cursor,
    Selection,
    Control,
    Native,
}

impl Region {
    const fn shows(self, effect: &'static str) -> Change {
        Change {
            region: self,
            effect,
        }
    }
}

impl Response {
    pub(crate) const fn first(self) -> Option<Change> {
        match self {
            Self::Local { first } | Self::Request { first, .. } => Some(first),
            Self::NoLocalPaint { .. } => None,
        }
    }

    pub(crate) const fn reply(self) -> Option<Change> {
        match self {
            Self::Local { .. } => None,
            Self::Request { reply, .. } => Some(reply),
            Self::NoLocalPaint { reply, .. } => reply,
        }
    }
}

impl Contract {
    const fn moving(mut self, motion: Motion) -> Self {
        self.motion = motion;
        self
    }

    const fn keeping(mut self, fixed: &'static [Region]) -> Self {
        self.fixed = fixed;
        self
    }
}

const fn local(setup: &'static str, first: Change) -> Contract {
    Contract {
        setup,
        response: Response::Local { first },
        motion: Motion::Stationary,
        fixed: &[Region::Window],
    }
}

const fn request(setup: &'static str, first: Change, reply: Change) -> Contract {
    Contract {
        response: Response::Request { first, reply },
        ..local(setup, first)
    }
}

const fn quiet(setup: &'static str, reason: Reason, reply: Option<Change>) -> Contract {
    Contract {
        setup,
        response: Response::NoLocalPaint { reason, reply },
        motion: Motion::Stationary,
        fixed: &[Region::Window],
    }
}

pub(crate) fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for &builtin in Builtin::ALL {
        let name = builtin.label();
        for route in builtins::routes(builtin) {
            let id = format!("command.{}", builtin.invocation().replace(['_', ' '], "-"));
            cases.push(Case {
                action: Action::Command(builtin),
                id,
                name,
                route,
                contract: builtins::contract(builtin, route),
            });
        }
    }

    for &gesture in Gesture::ALL {
        for route in gesture.routes() {
            cases.push(Case {
                action: Action::Direct(gesture),
                id: gesture.id().to_owned(),
                name: gesture.name(),
                route,
                contract: gesture.contract(),
            });
        }
    }

    cases
}
