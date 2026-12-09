use serde::{Deserialize, Serialize};

/// A live terminal notification with short, display-safe text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalNotice {
    /// Heading from the program, if supplied.
    pub title: Option<String>,
    /// Message from the program, if supplied.
    pub body: Option<String>,
}

impl TerminalNotice {
    /// Discard empty notices and strip control characters from both fields.
    #[must_use]
    pub fn from_text(title: &str, body: &str) -> Option<Self> {
        let title = display_title(title);
        let body = display_title(body);
        (title.is_some() || body.is_some()).then_some(Self { title, body })
    }
}

/// Program activity in increasing order of display priority.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(i32)]
pub enum Activity {
    /// No active task is known.
    #[default]
    Idle,
    /// The task finished.
    Done,
    /// The task is running.
    Working,
    /// The task failed.
    Error,
    /// The task needs attention to continue.
    Blocked,
}

/// Status fields reported by the program or host. Each report sets only the fields it needs.
#[derive(Default, Deserialize)]
pub struct ProgramStatus {
    /// The PTY accepts lines with echo disabled. Hide uncommitted input.
    #[serde(default)]
    pub private_input: bool,

    padding: Option<u8>,
    header: Option<String>,

    state: Option<String>,
    app: Option<String>,
    kind: Option<String>,
    title: Option<String>,
    msg: Option<String>,
    progress: Option<u64>,
}

/// Parse exactly six hexadecimal RGB digits without a leading number sign.
#[must_use]
pub fn parse_header_color(color: &str) -> Option<u32> {
    if color.len() != 6 || !color.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(color, 16).ok()
}

impl ProgramStatus {
    /// Read the requested padding if it is at most 32.
    #[must_use]
    pub fn padding(&self) -> Option<u8> {
        self.padding.filter(|padding| *padding <= 32)
    }

    /// Read a valid RGB header color, if present.
    pub fn header_color(&self) -> Option<u32> {
        self.header.as_deref().and_then(parse_header_color)
    }

    /// Return a program's explicit activity, including a request to show an idle process.
    /// An input-mode update or an unknown state does not identify a reporting program.
    #[must_use]
    pub fn reported_activity(&self) -> Option<Activity> {
        match self.state.as_deref()? {
            "idle" => Some(Activity::Idle),
            "working" => Some(Activity::Working),
            "blocked" => Some(Activity::Blocked),
            "done" => Some(Activity::Done),
            "error" => Some(Activity::Error),
            _ => None,
        }
    }

    /// Treat absent and unknown activity states as idle for the terminal indicator.
    #[must_use]
    pub fn activity(&self) -> Activity {
        self.reported_activity().unwrap_or_default()
    }

    /// Prefer the raw window title over the application name.
    #[must_use]
    pub fn heading(&self) -> Option<&str> {
        self.title.as_deref().or(self.app.as_deref())
    }

    /// Prefer the cleaned application name and fall back to the cleaned title.
    pub fn program_name(&self) -> Option<String> {
        self.app
            .as_deref()
            .and_then(display_title)
            .or_else(|| self.title.as_deref().and_then(display_title))
    }

    /// Percentage from the active program, if it reports one.
    #[must_use]
    pub fn progress(&self) -> Option<u8> {
        self.progress
            .and_then(|n| u8::try_from(n).ok())
            .filter(|&n| n <= 100)
    }

    /// Combine the state, task, message and progress for display.
    #[must_use]
    pub fn activity_detail(&self) -> String {
        let (state, kind) = match (self.reported_activity(), self.kind.as_deref()) {
            (Some(Activity::Blocked), Some("question")) => (Some("Question for you"), None),
            (Some(Activity::Blocked), Some("permission")) => (Some("Waiting for permission"), None),
            (Some(Activity::Blocked), Some("auth")) => (Some("Authentication required"), None),
            (None, kind) => (None, kind),
            (Some(Activity::Idle), kind) => (Some("Idle"), kind),
            (Some(Activity::Working), kind) => (Some("Working"), kind),
            (Some(Activity::Blocked), kind) => (Some("Blocked"), kind),
            (Some(Activity::Done), kind) => (Some("Done"), kind),
            (Some(Activity::Error), kind) => (Some("Failed"), kind),
        };

        let mut label = [state, kind, self.msg.as_deref()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");

        if let Some(progress) = self.progress() {
            use std::fmt::Write as _;

            if !label.is_empty() {
                label.push_str(" · ");
            }
            write!(label, "{progress}%").expect("writing to a String cannot fail");
        }

        label
    }
}

/// Remove control and direction override characters, limit the title to 96 characters and
/// discard blank titles.
#[must_use]
pub fn display_title(value: &str) -> Option<String> {
    let title: String = value
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(96)
        .collect();
    let title = title.trim();
    (!title.is_empty()).then(|| title.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{Activity, ProgramStatus};

    #[test]
    fn only_an_explicit_idle_report_identifies_a_program() {
        for state in [None, Some("clear"), Some("unknown")] {
            let status = ProgramStatus {
                state: state.map(str::to_owned),
                private_input: true,
                ..ProgramStatus::default()
            };
            assert_eq!(status.reported_activity(), None);
            assert_eq!(status.activity(), Activity::Idle);
            assert_eq!(status.activity_detail(), "");
        }

        let status = ProgramStatus {
            state: Some("idle".into()),
            msg: Some("Ready".into()),
            ..ProgramStatus::default()
        };
        assert_eq!(status.reported_activity(), Some(Activity::Idle));
        assert_eq!(status.activity_detail(), "Idle · Ready");
    }

    #[test]
    fn blocked_reports_describe_the_action_and_keep_the_message() {
        for (kind, title) in [
            (Some("question"), "Question for you"),
            (Some("permission"), "Waiting for permission"),
            (Some("auth"), "Authentication required"),
            (Some("other"), "Blocked · other"),
            (None, "Blocked"),
        ] {
            let report = ProgramStatus {
                state: Some("blocked".into()),
                kind: kind.map(str::to_owned),
                msg: Some("Build".into()),
                progress: Some(35),
                ..ProgramStatus::default()
            };
            assert_eq!(report.activity(), Activity::Blocked);
            assert_eq!(report.activity_detail(), format!("{title} · Build · 35%"));
        }
    }
}
