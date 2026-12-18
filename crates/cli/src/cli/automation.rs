//! Convert terminal input and output requests to workspace commands.

use super::{Destination, stream};
use anyhow::{Context as _, Result, bail, ensure};
use clap::builder::{PossibleValuesParser, TypedValueParser};
use clap::{ArgGroup, Subcommand};
use kade_config::key;
use kade_protocol::api::block::{BlockEvent, CaptureFormat, CaptureRange};
use kade_protocol::api::framing::MAX_SEND_BYTES;
use kade_protocol::api::request::{ApiRequest, BlockRequest, ServerRequest, TerminalRequest};
use kade_protocol::api::server::WaitTarget;
use kade_protocol::terminal::KeyAction;
use std::error::Error;
use std::io::{self, Read as _};
use std::str::FromStr;
use strum::VariantNames;

fn variants<T>() -> impl TypedValueParser<Value = T>
where
    T: VariantNames + Clone + Send + Sync + FromStr + 'static,
    T::Err: Into<Box<dyn Error + Send + Sync>>,
{
    PossibleValuesParser::new(T::VARIANTS.iter().copied()).try_map(|value| value.parse::<T>())
}

#[derive(Subcommand)]
pub(crate) enum Automation {
    /// Wait for a block to exit or a window or session to close.
    ///
    /// Returns the process status, zero for a closed window or session, or 124 on timeout.
    /// Put options before -- when a block name starts with a dash.
    #[command(group(ArgGroup::new("target").required(true).args(["block", "window", "session"])))]
    Wait {
        block: Option<String>,
        #[arg(long, value_name = "WINDOW")]
        window: Option<String>,
        #[arg(long, value_name = "SESSION")]
        session: Option<String>,
        /// Wait up to this long. Use whole seconds, ms, s, m or h. Zero checks immediately.
        #[arg(long, value_name = "DURATION", value_parser = timeout_ms)]
        timeout: Option<u64>,
    },
    /// Print a block's history. A completed job has only saved plain text.
    Capture {
        block: String,
        /// Print only the active screen.
        #[arg(long, conflicts_with = "scrollback")]
        screen: bool,
        /// Include scrollback (the default).
        #[arg(long)]
        scrollback: bool,
        /// Stop before the cursor.
        #[arg(long)]
        to_cursor: bool,
        #[arg(long, default_value = "text", value_parser = variants::<CaptureFormat>())]
        format: CaptureFormat,
    },
    /// Send text to a terminal. Read standard input when TEXT is absent.
    Send {
        /// Send Enter after the text.
        #[arg(long)]
        submit: bool,
        block: String,
        #[arg(allow_hyphen_values = true)]
        text: Option<String>,
    },
    /// Send a key or a key combination.
    SendKey {
        block: String,
        key: String,
        #[arg(long, default_value = "press", value_parser = variants::<KeyAction>())]
        action: KeyAction,
    },
}

impl Automation {
    pub(super) fn command(self, destination: &Destination) -> Result<ApiRequest> {
        Ok(match self {
            Self::Wait {
                block,
                window,
                session,
                timeout,
            } => {
                let target = if let Some(id) = window {
                    WaitTarget::Window {
                        id: super::targets::Targets::new(destination).window(&id)?,
                    }
                } else if let Some(id) = session {
                    WaitTarget::Session {
                        id: super::targets::Targets::new(destination).session(&id)?,
                    }
                } else {
                    WaitTarget::Terminal {
                        terminal: stream::terminal(destination, &block.context("Missing block")?)?,
                    }
                };
                ApiRequest::Server(ServerRequest::Wait {
                    target,
                    timeout_ms: timeout,
                })
            }
            Self::Capture {
                block,
                screen,
                to_cursor,
                format,
                ..
            } => ApiRequest::Terminal(TerminalRequest::Capture {
                terminal: stream::terminal(destination, &block)?,
                format,
                range: match (to_cursor, screen) {
                    (true, screen_only) => CaptureRange::ToCursor { screen_only },
                    (false, true) => CaptureRange::Screen,
                    (false, false) => CaptureRange::History,
                },
            }),
            Self::Send {
                block,
                text,
                submit,
            } => {
                let terminal = stream::terminal(destination, &block)?;
                let mut text = match text {
                    Some(text) => text,
                    None => read_input(submit)?,
                };
                if submit {
                    text.push('\r');
                }
                ApiRequest::Block(BlockRequest::Event {
                    process: terminal,
                    event: BlockEvent::Text(text),
                })
            }
            Self::SendKey { block, key, action } => ApiRequest::Block(BlockRequest::Event {
                process: stream::terminal(destination, &block)?,
                event: BlockEvent::Key(key::input(&key, action)?),
            }),
        })
    }
}

pub(super) fn timeout_ms(value: &str) -> Result<u64> {
    let split = value
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(value.len());
    let (count, unit) = value.split_at(split);
    let factor = match unit {
        "ms" => 1,
        "" | "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        _ => bail!("Expected a timeout in ms, s, m, or h"),
    };

    count
        .parse::<u64>()
        .context("Expected a whole number for the timeout")?
        .checked_mul(factor)
        .context("Timeout is too large")
}

fn read_input(submit: bool) -> Result<String> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_SEND_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_SEND_BYTES,
        "Terminal input exceeds 64 KiB"
    );

    let mut text = String::from_utf8(bytes).context("Terminal input must be UTF-8")?;
    if submit
        && let Some(line) = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix('\n'))
    {
        text.truncate(line.len());
    }

    Ok(text)
}
