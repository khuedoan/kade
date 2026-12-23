//! Guided setup shares the palette and dispatches the same actions as the workspace.

mod setup;
use self::setup::{Integration, Review};
pub(crate) use self::setup::{Outcome, Setup};

use crate::actions::{Command, PaletteItems, matches_query};
use kade_config::commands::Builtin;
use kade_protocol::api::window::SplitDirection;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Topic {
    Home,
    Workspace,
    Appearance,
    Machines,
}

pub(crate) enum Guide {
    Topic(Topic),
    Review(Review),
    Loading,
}

impl Guide {
    pub(crate) fn placeholder(&self) -> &'static str {
        match self {
            Self::Topic(Topic::Home) => "Getting started…",
            Self::Topic(Topic::Workspace) => "Sessions, tabs and panes…",
            Self::Topic(Topic::Appearance) => "Appearance…",
            Self::Topic(Topic::Machines) => "Machines…",
            Self::Review(review) => review.placeholder(),
            Self::Loading => "Setting up this computer…",
        }
    }

    pub(crate) fn items<'a>(
        &'a self,
        query: &str,
        builtin: impl Fn(Builtin) -> Option<(Command, &'a str, &'a str)>,
        available: impl Fn(&Command) -> bool,
    ) -> PaletteItems<'a> {
        let mut rows: PaletteItems<'a> = Vec::new();
        match self {
            Self::Loading => return rows,
            Self::Topic(Topic::Home) => {
                rows.push((
                    Command::Guide(Topic::Workspace),
                    "Workspace",
                    "Sessions, tabs and panes",
                ));
                rows.push((
                    Command::Guide(Topic::Appearance),
                    "Appearance",
                    "Theme, font, and sidebar",
                ));
                for integration in [Integration::Agents, Integration::Terminal] {
                    let preview = Command::Setup(Setup::Preview(integration));
                    if available(&preview) {
                        rows.push((preview, integration.label(), "Review setup"));
                    }
                }
                rows.push((
                    Command::Guide(Topic::Machines),
                    "Machines",
                    "Connect and share",
                ));
            }
            Self::Topic(Topic::Workspace) => {
                rows.extend(
                    [
                        Builtin::NewSession,
                        Builtin::NewTab,
                        Builtin::Split(SplitDirection::BestFit),
                        Builtin::QuickTerminal,
                        Builtin::QuickPreview,
                    ]
                    .into_iter()
                    .filter_map(builtin),
                );
            }
            Self::Topic(Topic::Appearance) => {
                rows.extend(
                    [
                        Builtin::IncreaseFontSize,
                        Builtin::DecreaseFontSize,
                        Builtin::ResetFontSize,
                        Builtin::ToggleSidebar,
                        Builtin::OpenSettings,
                        Builtin::OpenConfig,
                    ]
                    .into_iter()
                    .filter_map(builtin),
                );
            }
            Self::Topic(Topic::Machines) => {
                rows.extend(builtin(Builtin::ConnectToHost));
                if available(&Command::PairDevice) {
                    rows.push((
                        Command::PairDevice,
                        "Connect to this machine",
                        "Invite code or QR",
                    ));
                }
                rows.extend(builtin(Builtin::RemoteHosts));
            }
            Self::Review(review) => review.append(&mut rows),
        }
        if !matches!(self, Self::Topic(Topic::Home)) {
            rows.push((Command::Guide(Topic::Home), "Back to Getting Started", ""));
        }
        rows.retain(|(_, label, hint)| matches_query(query, [label, hint]));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guide_filters_unavailable_operations_and_preserves_action_identity() {
        let home = Guide::Topic(Topic::Home);
        assert!(home.items("setup", |_| None, |_| false).is_empty());
        let preview = home.items("agent", |_| None, |_| true);
        assert!(matches!(
            preview.as_slice(),
            [(Command::Setup(Setup::Preview(Integration::Agents)), _, _)]
        ));
        let workspace = Guide::Topic(Topic::Workspace);
        let split = Builtin::Split(SplitDirection::BestFit);
        let choices = workspace.items(
            "",
            |action| (action == split).then(|| (Command::from(action), action.label(), "key")),
            |_| false,
        );
        assert!(
            matches!(&choices[..], [(Command::Action(selected), _, "key"), (Command::Guide(Topic::Home), _, _)] if *selected == split)
        );
    }
}
