use super::Destination;
use super::targets::Targets;
use anyhow::Result;
use clap::{Args, ValueEnum};
use kade_protocol::api::request::{ApiRequest, SessionRequest};
use kade_protocol::api::session::{Direction, SessionScope};

#[derive(Args)]
pub(crate) struct Focus {
    /// Select a named session by name or ID.
    #[arg(short, long)]
    session: Option<String>,
    /// Select the windows outside named sessions.
    #[arg(long, conflicts_with = "session")]
    ungrouped: bool,
    /// Continue from the opposite edge when no neighbor remains.
    #[arg(long)]
    wrap: bool,
    /// Use next and prev for panes in layout order.
    #[arg(value_enum)]
    step: Step,
}

#[derive(Clone, Copy, ValueEnum)]
enum Step {
    Next,
    Prev,
    NextWindow,
    PrevWindow,
    Left,
    Right,
    Up,
    Down,
}

impl Focus {
    pub(super) fn run(self, destination: &Destination) -> Result<()> {
        let scope = if self.ungrouped {
            SessionScope::Ungrouped
        } else {
            Targets::new(destination).focus_scope(self.session.as_deref())?
        };
        let wrap = self.wrap;
        let direction = |direction| SessionRequest::FocusDirection {
            scope,
            direction,
            wrap,
        };
        let request = match self.step {
            Step::Next => SessionRequest::FocusNextPane { scope, wrap },
            Step::Prev => SessionRequest::FocusPreviousPane { scope, wrap },
            Step::NextWindow => SessionRequest::FocusNextWindow { scope, wrap },
            Step::PrevWindow => SessionRequest::FocusPreviousWindow { scope, wrap },
            Step::Left => direction(Direction::Left),
            Step::Right => direction(Direction::Right),
            Step::Up => direction(Direction::Up),
            Step::Down => direction(Direction::Down),
        };

        let version = destination
            .request(&ApiRequest::Session(request))?
            .version()?;
        super::print_api(&version)
    }
}
