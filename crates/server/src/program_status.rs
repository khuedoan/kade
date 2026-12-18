//! Resolve program status reports and the headline shown for a pane.

use data_encoding::DecodeError;
use kade_protocol::terminal::{self, Activity};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::result;
use std::string::FromUtf8Error;
use thiserror::Error;
use unicode_general_category::{self as category, GeneralCategory};

#[derive(Debug, Error)]
pub(crate) enum ReportError {
    #[error(transparent)]
    Encoding(#[from] DecodeError),
    #[error(transparent)]
    Text(#[from] FromUtf8Error),
    #[error("Text too long")]
    Limit,
    #[error("Control character in report")]
    Control,
    #[error("Non-ASCII report")]
    NonAscii,
    #[error("Status key too long")]
    Key,
    #[error("Invalid status ID")]
    Id,
    #[error("Application name too long")]
    App,
}

type Result<T> = result::Result<T, ReportError>;

pub(crate) const QUERY_REPLY: &[u8] =
    b"\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

pub(crate) fn decode(value: &str, limit: usize) -> Result<String> {
    if value.len() > 4 * limit.div_ceil(3) {
        return Err(ReportError::Limit);
    }

    let bytes = crate::decode_base64(value.as_bytes())?;
    if bytes.len() > limit {
        return Err(ReportError::Limit);
    }

    let text = String::from_utf8(bytes)?;
    if text.chars().any(char::is_control) {
        return Err(ReportError::Control);
    }

    Ok(text)
}

pub(crate) enum Report {
    Prompt,
    Reset,
    Status(Vec<u8>),
}

const MAX_RECORDS: usize = 256;
const KINDS: &[&str] = &["permission", "question", "auth"];

fn segment(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.+-".contains(&c))
}

fn parse_fields(data: &[u8]) -> Result<HashMap<&str, &str>> {
    let data = str::from_utf8(data)
        .ok()
        .filter(|s| s.is_ascii())
        .ok_or(ReportError::NonAscii)?;
    let mut fields = HashMap::new();
    for pair in data.split(':') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = key.trim();
        if key.len() > 16 {
            return Err(ReportError::Key);
        }
        if pair.contains('=') && !key.is_empty() && key.bytes().all(|c| c.is_ascii_alphabetic()) {
            fields.insert(key, value.trim());
        }
    }

    Ok(fields)
}

fn parse_progress(value: &str) -> Option<u8> {
    if value.len() > 3 || !value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }

    value.parse::<u8>().ok().filter(|&percent| percent <= 100)
}

struct Record {
    id: String,
    activity: Activity,
    details: Map<String, Value>,
}

#[derive(Default)]
pub(crate) struct Records(Vec<Record>);

impl Records {
    pub(crate) fn apply(&mut self, report: Report) -> Option<Map<String, Value>> {
        match report {
            Report::Prompt => self.prompt(),
            Report::Reset => *self = Self::default(),
            Report::Status(bytes) => self.report(&bytes).ok()?,
        }

        Some(self.headline())
    }

    fn prompt(&mut self) {
        self.0
            .retain(|record| !matches!(record.activity, Activity::Working | Activity::Blocked));
    }

    fn report(&mut self, data: &[u8]) -> Result<()> {
        use serde::de::{Deserialize as _, IntoDeserializer as _};

        let fields = parse_fields(data)?;
        let id = fields.get("id").copied().unwrap_or_default();
        if fields.contains_key("id")
            && (id.len() > 128 || id.split('/').count() > 8 || !id.split('/').all(segment))
        {
            return Err(ReportError::Id);
        }

        let mut details = Map::new();
        for (key, limit) in [("title", 192), ("msg", 2048)] {
            if let Some(value) = fields.get(key) {
                let text: String = decode(value, limit)?
                    .chars()
                    .filter(|&c| category::get_general_category(c) != GeneralCategory::Format)
                    .collect();
                details.insert(key.into(), json!(text));
            }
        }

        let app = fields.get("app").copied().unwrap_or_default();
        if app.len() > 32 {
            return Err(ReportError::App);
        }

        let state = fields.get("state").copied().unwrap_or_default();
        if state == "clear" {
            let prefix = format!("{id}/");
            self.0.retain(|record| {
                !id.is_empty() && record.id != id && !record.id.starts_with(&prefix)
            });
            return Ok(());
        }

        let activity: serde_json::Result<Activity> =
            Activity::deserialize(state.into_deserializer());
        let Ok(activity) = activity else {
            return Ok(());
        };

        if segment(app) {
            details.insert("app".into(), json!(app));
        }

        if let Some(padding) = fields
            .get("padding")
            .and_then(|value| value.parse::<u8>().ok())
            && padding <= 32
        {
            details.insert("padding".into(), json!(padding));
        }

        if let Some(color) = fields.get("header")
            && terminal::parse_header_color(color).is_some()
        {
            details.insert("header".into(), json!(color));
        }

        if activity == Activity::Blocked
            && let Some(kind) = fields.get("kind")
            && KINDS.contains(kind)
        {
            details.insert("kind".into(), json!(kind));
        }

        if matches!(activity, Activity::Working | Activity::Blocked)
            && let Some(progress) = fields
                .get("progress")
                .and_then(|value| parse_progress(value))
        {
            details.insert("progress".into(), json!(progress));
        }

        self.0.retain(|record| record.id != id);
        self.0.push(Record {
            id: id.into(),
            activity,
            details,
        });
        if self.0.len() > MAX_RECORDS {
            self.0.remove(0);
        }

        Ok(())
    }

    fn headline(&self) -> Map<String, Value> {
        // max_by_key selects the last record on a tie. Updates move to the end.
        let Some(selected) = self.0.iter().max_by_key(|record| record.activity) else {
            return Map::new();
        };

        let mut headline = Map::from_iter([
            ("id".into(), json!(selected.id)),
            ("state".into(), json!(selected.activity)),
        ]);
        for (key, value) in &selected.details {
            headline.insert(key.clone(), value.clone());
        }

        let mut parent = selected.id.as_str();
        while !headline.contains_key("app") && !parent.is_empty() {
            parent = parent.rsplit_once('/').map_or("", |(parent, _)| parent);
            if let Some(ancestor) = self.0.iter().find(|record| record.id == parent)
                && let Some(app) = ancestor.details.get("app")
            {
                headline.insert("app".into(), app.clone());
            }
        }

        headline
    }
}
