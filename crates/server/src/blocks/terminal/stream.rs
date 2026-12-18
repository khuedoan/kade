//! Parse strings once at the PTY boundary. Never interpret nested escapes in opaque strings.

use super::graphics::{self, Transfer};
use super::{FRAME_LIMIT, Output};
use crate::program_status::{self, Report};
use flume::{SendError, Sender};

type Sent = Result<(), SendError<Output>>;

const STATUS_LIMIT: usize = 4096;
const OSC_ENVELOPE: usize = b"\x1b]\x07".len();

#[derive(Clone, Copy)]
enum Mode {
    Collect,
    Pass,
    Discard,
}

#[derive(Clone, Copy)]
enum State {
    Text,
    Escape,
    String { mode: Mode, code: u8, escape: bool },
}

pub(super) struct Filter {
    output: Sender<Output>,
    state: State,
    body: Vec<u8>,
    display: Vec<u8>,
}

impl Filter {
    pub(super) const fn new(output: Sender<Output>) -> Self {
        Self {
            output,
            state: State::Text,
            body: Vec::new(),
            display: Vec::new(),
        }
    }

    pub(super) fn write(&mut self, bytes: &[u8]) -> Sent {
        if matches!(self.state, State::Text) && !bytes.contains(&27) {
            return self.send_display(bytes);
        }

        self.display.reserve(bytes.len());
        for &byte in bytes {
            self.state = match self.state {
                State::Text if byte == 27 => State::Escape,
                State::Text => {
                    self.display.push(byte);
                    State::Text
                }
                State::Escape => self.escape(byte)?,
                State::String { mode, code, escape } => self.string(mode, code, escape, byte)?,
            };
        }

        self.flush()
    }

    pub(super) fn finish(mut self) -> Sent {
        if matches!(self.state, State::Escape) {
            self.display.push(27);
        }
        self.flush()
    }

    fn escape(&mut self, byte: u8) -> Result<State, SendError<Output>> {
        let mode = match byte {
            b']' | b'_' => Mode::Collect,
            b'P' | b'X' | b'^' => {
                self.display.extend([27, byte]);
                Mode::Pass
            }
            27 => {
                self.display.push(27);
                return Ok(State::Escape);
            }
            _ => {
                self.display.extend([27, byte]);
                if byte == b'c' {
                    self.emit(Output::Report(Report::Reset))?;
                }
                return Ok(State::Text);
            }
        };

        Ok(State::String {
            mode,
            code: byte,
            escape: false,
        })
    }

    fn string(
        &mut self,
        mut mode: Mode,
        code: u8,
        escape: bool,
        byte: u8,
    ) -> Result<State, SendError<Output>> {
        let osc = code == b']';
        let terminator = escape && byte == b'\\' || osc && byte == 7;
        let cancel = matches!(byte, 24 | 26);

        match mode {
            Mode::Pass => self.display.push(byte),
            Mode::Discard => (),
            Mode::Collect if cancel => self.body.clear(),
            Mode::Collect if terminator => {
                if byte == b'\\' {
                    self.body.pop();
                }

                if osc {
                    self.osc(byte)?;
                } else {
                    self.apc()?;
                }

                self.body.clear();
            }
            Mode::Collect => {
                self.body.push(byte);
                if self.body.len() > FRAME_LIMIT
                    || (osc
                        && self.body.starts_with(b"7501;")
                        && self.body.len() + OSC_ENVELOPE > STATUS_LIMIT)
                {
                    self.body.clear();
                    mode = Mode::Discard;
                } else if !self.intercept(osc) {
                    self.display.extend([27, code]);
                    self.display.append(&mut self.body);
                    mode = Mode::Pass;
                }
            }
        }

        Ok(if terminator || cancel {
            State::Text
        } else {
            State::String {
                mode,
                code,
                escape: byte == 27,
            }
        })
    }

    fn intercept(&self, osc: bool) -> bool {
        if !osc {
            return self.body.first() == Some(&b'G');
        }

        [b"7501;".as_slice(), b"7577;", b"133;"]
            .iter()
            .any(|prefix| self.body.starts_with(prefix) || prefix.starts_with(&self.body))
    }

    fn osc(&mut self, end: u8) -> Sent {
        if let Some(data) = self.body.strip_prefix(b"7501;") {
            return if data.trim_ascii() == b"?" {
                self.emit(Output::Reply(program_status::QUERY_REPLY.to_vec()))
            } else {
                self.emit(Output::Report(Report::Status(data.to_vec())))
            };
        }

        if self.body.starts_with(b"7577;") {
            self.emit(Output::Restart(self.body[b"7577;".len()..].to_vec()))?;
            return Ok(());
        }

        if self
            .body
            .strip_prefix(b"133;")
            .is_some_and(|data| data.split(|&b| b == b';').next() == Some(b"A"))
        {
            self.emit(Output::Report(Report::Prompt))?;
        }

        self.display.extend(b"\x1b]");
        self.display.append(&mut self.body);
        self.display.extend(if end == 7 {
            b"\x07".as_slice()
        } else {
            b"\x1b\\"
        });

        Ok(())
    }

    fn apc(&mut self) -> Sent {
        match graphics::resolve(&self.body) {
            Transfer::Pass => {
                self.display.extend(b"\x1b_");
                self.display.append(&mut self.body);
                self.display.extend(b"\x1b\\");
            }
            Transfer::Response(Some(reply)) => self.emit(Output::Reply(reply))?,
            Transfer::Response(None) => (),
            Transfer::Direct(image) => {
                self.flush()?;

                for chunk in image.chunks() {
                    self.send_display(&chunk)?;
                }
            }
        }

        Ok(())
    }

    fn emit(&mut self, output: Output) -> Sent {
        self.flush()?;
        self.output.send(output)
    }

    fn send_display(&self, bytes: &[u8]) -> Sent {
        for chunk in bytes.chunks(FRAME_LIMIT) {
            self.output.send(Output::Display(chunk.into()))?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Sent {
        self.send_display(&self.display)?;
        self.display.clear();
        Ok(())
    }
}

#[cfg(test)]
mod reports;
#[cfg(test)]
mod tests;
