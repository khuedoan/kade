//! Let the bundled CLI plan changes for this account. Review the plan again if paths change.

use super::Guide;
use crate::actions::{Command, Page, Palette, PaletteItems};
use crate::connection;
use anyhow::{Result, bail};
use serde::Deserialize;
use std::process::{self, Stdio};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Integration {
    Agents,
    Terminal,
}

impl Integration {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Agents => "Coding agents",
            Self::Terminal => "Terminal and SSH",
        }
    }

    const fn command(self) -> &'static str {
        match self {
            Self::Agents => "skill",
            Self::Terminal => "terminfo",
        }
    }

    fn invoke(self, preview: bool) -> Result<Vec<u8>> {
        let mut cli = process::Command::new(connection::cli()?);
        cli.args([self.command(), "setup", "--json"])
            .env_remove("KADE_SOCKET")
            .stdin(Stdio::null());
        if preview {
            cli.arg("--dry-run");
        }
        let output = cli.output()?;
        if !output.status.success() {
            let error = String::from_utf8_lossy(&output.stderr);
            let message = error.lines().next().unwrap_or("Setup failed");
            bail!("{}", message.chars().take(240).collect::<String>());
        }
        Ok(output.stdout)
    }

    fn inspect(self) -> Result<Review> {
        #[derive(Deserialize)]
        struct Agents {
            files: Vec<File>,
        }
        #[derive(Deserialize)]
        struct File {
            path: String,
            state: State,
            review: bool,
        }
        #[derive(Deserialize, PartialEq)]
        enum State {
            Write,
            Unchanged,
        }
        #[derive(Deserialize)]
        struct Terminal {
            changes: Vec<String>,
        }

        let bytes = self.invoke(true)?;
        let (paths, codex) = match self {
            Self::Agents => {
                let Agents { files } = serde_json::from_slice(&bytes)?;
                let codex = files.iter().any(|file| file.review);
                let paths = files
                    .into_iter()
                    .filter(|file| file.state == State::Write)
                    .map(|file| file.path)
                    .collect();
                (paths, codex)
            }
            Self::Terminal => {
                let Terminal { changes } = serde_json::from_slice(&bytes)?;
                (changes, false)
            }
        };
        Ok(Review {
            integration: self,
            paths: paths.into(),
            codex,
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Review {
    integration: Integration,
    paths: Arc<[String]>,
    codex: bool,
}

impl Review {
    pub(super) fn placeholder(&self) -> &'static str {
        if self.paths.is_empty() {
            return "Already set up on this computer";
        }
        "Files to change on this computer…"
    }

    pub(super) fn append<'a>(&'a self, rows: &mut PaletteItems<'a>) {
        let command = format!("kade {} setup --dry-run", self.integration.command());
        rows.push((
            Command::CopyPath(command),
            "Copy setup check",
            "For another machine",
        ));
        for path in &*self.paths {
            rows.push((Command::CopyPath(path.clone()), path, "Copy path"));
        }
        if !self.paths.is_empty() {
            let label = match self.integration {
                Integration::Agents => "Install coding agent files",
                Integration::Terminal => "Set up terminal and SSH",
            };
            rows.push((
                Command::Setup(Setup::Install(self.clone())),
                label,
                "This computer",
            ));
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Setup {
    Preview(Integration),
    Install(Review),
}

pub(crate) enum Outcome {
    Review(Review),
    Installed(&'static str),
}

impl Setup {
    pub(crate) fn available(&self, palette: Option<&Palette>) -> bool {
        match self {
            Self::Preview(_) => true,
            Self::Install(review) => {
                !review.paths.is_empty()
                    && matches!(palette.map(|p| &p.page),
                Some(Page::GettingStarted(Guide::Review(active))) if active == review)
            }
        }
    }

    pub(crate) const fn progress(&self) -> &'static str {
        match self {
            Self::Preview(_) => "Checking files…",
            Self::Install(_) => "Installing…",
        }
    }

    pub(crate) fn run(self) -> Result<Outcome> {
        let review = match self {
            Self::Preview(integration) => return Ok(Outcome::Review(integration.inspect()?)),
            Self::Install(review) => review,
        };
        let current = review.integration.inspect()?;
        if current != review {
            return Ok(Outcome::Review(current));
        }

        review.integration.invoke(false)?;
        let message = match review.integration {
            Integration::Agents if review.codex => {
                "Installed. Review the Kade hook in Codex with /hooks."
            }
            Integration::Agents => "Installed. Start a new agent session to use Kade.",
            Integration::Terminal => "Installed. Open a new terminal to use these settings.",
        };
        Ok(Outcome::Installed(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_current_review_can_apply_a_nonempty_plan() {
        let preview = |path: &str| Review {
            integration: Integration::Agents,
            paths: vec![path.to_string()].into(),
            codex: true,
        };
        let review = preview("settings.json");
        let install = Setup::Install(review.clone());
        let palette = Palette::new(Page::GettingStarted(Guide::Review(review)));
        assert!(install.available(Some(&palette)));
        assert!(!install.available(None));
        assert!(!Setup::Install(preview("other.json")).available(Some(&palette)));
        let done = Guide::Review(Review {
            integration: Integration::Agents,
            paths: Arc::default(),
            codex: false,
        });
        assert!(done.items("install", |_| None, |_| true).is_empty());
    }
}
