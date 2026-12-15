use super::{Builtin, Direction, ModeCommand, Origin};
use kade_protocol::api::window::PanePercent;
use kade_protocol::{BlockId, SessionId, WindowId};
use std::borrow::Cow;
use std::fmt;

/// A signed distance relative to the current scroll position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollbackAmount {
    /// A whole number of terminal lines.
    Lines(i32),
    /// A fraction of the visible terminal height.
    PageFraction(f32),
}

/// A desktop action after parsing its ID and any argument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Invocation {
    /// A command that also appears in the palette.
    Builtin(Builtin),
    /// Select the session on the active host.
    SelectSession(SessionId),
    /// Activate a window by its persistent ID.
    SelectWindow(WindowId),
    /// Close one placed block on the current host.
    CloseBlock(BlockId),
    /// Give the focused side a share of a split identified by its edge.
    Resize(Direction, PanePercent),
    /// Scroll the active pane.
    ScrollBy(ScrollbackAmount),
    /// Move the pane to a zero-based tab position.
    MoveToWindowAt(usize),
    /// Activate a zero-based tab position.
    WindowAt(usize),
}

/// A command form whose argument is supplied at invocation time.
#[derive(Clone, Copy)]
struct Syntax {
    usage: &'static str,
    label: &'static str,
    client: bool,
    parse: fn(&str) -> Option<Invocation>,
}

impl Syntax {
    fn id(self) -> &'static str {
        self.usage.split_once(' ').expect("action with arguments").0
    }
}

const SESSION: Syntax = Syntax {
    usage: "session.select SESSION_ID",
    label: "Select session",
    client: true,
    parse: |arg| Some(Invocation::SelectSession(arg.parse().ok()?)),
};
const WINDOW: Syntax = Syntax {
    usage: "window.select WINDOW_ID",
    label: "Select tab",
    client: true,
    parse: |arg| Some(Invocation::SelectWindow(arg.parse().ok()?)),
};
const CLOSE: Syntax = Syntax {
    usage: "block.close BLOCK_ID",
    label: "Close block in current tab",
    client: false,
    parse: |arg| Some(Invocation::CloseBlock(arg.parse().ok()?)),
};
const RESIZE: Syntax = Syntax {
    usage: "pane.resize EDGE PERCENT",
    label: "Resize focused side of a split",
    client: true,
    parse: resize,
};
const SCROLL: Syntax = Syntax {
    usage: "terminal.scroll AMOUNT UNIT",
    label: "Scroll by lines or pages",
    client: true,
    parse: |arg| scroll_amount(arg).map(Invocation::ScrollBy),
};
const WINDOW_AT: Syntax = Syntax {
    usage: "window.select N",
    label: "Select tab by position",
    client: true,
    parse: |arg| tab_index(arg).map(Invocation::WindowAt),
};
const MOVE_TO: Syntax = Syntax {
    usage: "pane.move_to_window N",
    label: "Move pane to tab by position",
    client: true,
    parse: |arg| tab_index(arg).map(Invocation::MoveToWindowAt),
};

const FORMS: [Syntax; 7] = [SESSION, WINDOW, CLOSE, RESIZE, SCROLL, WINDOW_AT, MOVE_TO];

impl Invocation {
    /// Action forms in addition to the finite list of palette choices.
    pub fn forms() -> impl Iterator<Item = (&'static str, &'static str, bool)> {
        FORMS
            .into_iter()
            .map(|form| (form.usage, form.label, form.client))
    }

    const fn syntax(self) -> Option<Syntax> {
        let form = match self {
            Self::Builtin(_) => return None,
            Self::SelectSession(_) => SESSION,
            Self::SelectWindow(_) => WINDOW,
            Self::CloseBlock(_) => CLOSE,
            Self::Resize(..) => RESIZE,
            Self::ScrollBy(_) => SCROLL,
            Self::WindowAt(_) => WINDOW_AT,
            Self::MoveToWindowAt(_) => MOVE_TO,
        };
        Some(form)
    }

    /// Authorize a fully parsed request, including its arguments.
    #[must_use]
    pub fn allows(self, origin: Origin) -> bool {
        match self {
            Self::Builtin(action) => action.allows(origin),
            _ => origin == Origin::Client && self.syntax().is_some_and(|form| form.client),
        }
    }

    /// Resolve one ID without consulting UI labels.
    #[must_use]
    pub fn parse(id: &str) -> Option<Self> {
        if let Some(action) = Builtin::parse(id) {
            return Some(Self::Builtin(action));
        }
        let (action, argument) = id.split_once(' ')?;
        FORMS
            .iter()
            .filter(|form| form.id() == action)
            .find_map(|form| (form.parse)(argument))
    }
}

fn resize(argument: &str) -> Option<Invocation> {
    let (edge, percent) = argument.split_once(' ')?;
    if !(1..=2).contains(&percent.len()) || !percent.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Invocation::Resize(
        Direction::parse(edge)?,
        percent.parse().ok()?,
    ))
}

impl fmt::Display for Invocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(form) = self.syntax() {
            write!(f, "{} ", form.id())?;
        }
        match self {
            Self::Builtin(command) => f.write_str(command.invocation()),
            Self::SelectWindow(id) => id.fmt(f),
            Self::SelectSession(id) => id.fmt(f),
            Self::CloseBlock(id) => id.fmt(f),
            Self::Resize(edge, percent) => write!(f, "{} {}", edge.name(), percent.get()),
            Self::MoveToWindowAt(index) | Self::WindowAt(index) => write!(f, "{}", index + 1),
            Self::ScrollBy(ScrollbackAmount::Lines(n)) => write!(f, "{n} lines"),
            Self::ScrollBy(ScrollbackAmount::PageFraction(p)) => write!(f, "{p} pages"),
        }
    }
}

fn tab_index(argument: &str) -> Option<usize> {
    let [digit @ b'1'..=b'9'] = argument.as_bytes() else {
        return None;
    };
    Some(usize::from(*digit - b'1'))
}

fn scroll_amount(argument: &str) -> Option<ScrollbackAmount> {
    let (amount, unit) = argument.split_once(' ')?;
    match unit {
        "lines" => {
            let lines: i32 = amount.parse().ok()?;
            (lines != 0).then_some(ScrollbackAmount::Lines(lines))
        }
        "pages" => {
            let fraction: f32 = amount.parse().ok()?;
            (fraction != 0. && fraction.abs() <= 1.)
                .then_some(ScrollbackAmount::PageFraction(fraction))
        }
        _ => None,
    }
}

/// Display a shortcut hint while keeping user-defined action names intact.
#[must_use]
pub fn binding_label(id: &str) -> Cow<'_, str> {
    match Invocation::parse(id) {
        Some(Invocation::Builtin(action)) => Cow::Borrowed(action.label()),
        Some(Invocation::SelectSession(_)) => Cow::Borrowed("Select session"),
        Some(Invocation::SelectWindow(_)) => Cow::Borrowed("Select tab"),
        Some(Invocation::CloseBlock(_)) => Cow::Borrowed("Close block"),
        Some(Invocation::Resize(edge, percent)) => {
            format!("Resize {} edge to {}%", edge.name(), percent.get()).into()
        }
        Some(Invocation::MoveToWindowAt(index)) => format!("Move pane to tab {}", index + 1).into(),
        Some(Invocation::WindowAt(index)) => format!("Switch to tab {}", index + 1).into(),
        Some(Invocation::ScrollBy(ScrollbackAmount::Lines(lines))) => {
            format!("Scroll by {lines} lines").into()
        }
        Some(Invocation::ScrollBy(ScrollbackAmount::PageFraction(pages))) => {
            format!("Scroll by {pages} pages").into()
        }
        None => match ModeCommand::parse(id) {
            Some(ModeCommand::Enter(mode)) => format!("Enter shortcut mode {mode}").into(),
            Some(ModeCommand::Exit) => Cow::Borrowed("Exit shortcut mode"),
            Some(ModeCommand::ExitAll) => Cow::Borrowed("Exit all shortcut modes"),
            None => Cow::Borrowed(id),
        },
    }
}
