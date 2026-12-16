//! OpenSSH starts the calling binary as its prompt helper. Answers stay in memory.
use super::{Error, Question, Result};
use async_channel::{Receiver, Sender, TryRecvError};
use std::env;
use std::fs::Permissions;
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::Shutdown;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;
use std::time::Duration;

const SOCKET: &str = "KADE_SSH_PROMPT_SOCKET";
const LIMIT: u64 = 8192;

/// Check for a private SSH prompt before normal startup. Print the returned
/// answer verbatim and exit when this process was started by OpenSSH.
///
/// # Errors
/// Fails if the private channel or question is invalid or the user canceled.
pub fn helper() -> Result<Option<String>> {
    let Some(path) = env::var_os(SOCKET) else {
        return Ok(None);
    };
    let mut stream = UnixStream::connect(path)?;
    let question = env::args().nth(1).ok_or(Error::Prompt)?;
    let notify = env::var("SSH_ASKPASS_PROMPT").as_deref() == Ok("none");
    stream.write_all(&[u8::from(notify)])?;
    stream.write_all(question.as_bytes())?;
    stream.shutdown(Shutdown::Write)?;
    let mut answer = String::new();
    stream.take(LIMIT).read_to_string(&mut answer)?;
    if notify {
        return Ok(Some(String::new()));
    }
    if !answer.ends_with('\n') {
        return Err(Error::Canceled);
    }
    Ok(Some(answer))
}

pub(super) struct Prompts {
    listener: UnixListener,
    pending: Option<(UnixStream, Receiver<String>)>,
    _directory: tempfile::TempDir,
}

impl Prompts {
    pub(super) fn prepare(ssh: &mut Command) -> Result<Self> {
        let directory = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        let path = directory.path().join("ssh");
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        ssh.env("SSH_ASKPASS", env::current_exe()?)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env(SOCKET, path);
        Ok(Self {
            listener,
            pending: None,
            _directory: directory,
        })
    }

    pub(super) fn answer(&mut self, questions: &Sender<Question>) -> Result<bool> {
        if let Some((stream, response)) = &mut self.pending {
            match response.try_recv() {
                Ok(reply) => writeln!(stream, "{reply}")?,
                Err(TryRecvError::Empty) => return Ok(true),
                Err(TryRecvError::Closed) => return Err(Error::Canceled),
            }
            self.pending = None;
            return Ok(true);
        }
        let (mut stream, _) = match self.listener.accept() {
            Ok(pair) => pair,
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut notify = [0];
        stream.read_exact(&mut notify)?;
        let mut message = String::new();
        (&stream).take(LIMIT).read_to_string(&mut message)?;
        if message.len() as u64 >= LIMIT {
            return Err(Error::Prompt);
        }
        let answer = if notify == [1] {
            None
        } else {
            let (answer, response) = async_channel::bounded(1);
            self.pending = Some((stream, response));
            Some(answer)
        };
        questions
            .send_blocking(Question { message, answer })
            .map_err(|_| Error::Canceled)?;
        Ok(self.pending.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context as _, Result};

    #[test]
    fn touch_notice_does_not_block_the_next_prompt() -> Result<()> {
        let mut prompts = Prompts::prepare(&mut Command::new("ssh")).context("Preparing socket")?;
        let (tx, rx) = async_channel::bounded(1);
        let path = prompts
            .listener
            .local_addr()?
            .as_pathname()
            .unwrap()
            .to_owned();
        let send = |bytes: &[u8]| -> Result<UnixStream> {
            let mut stream = UnixStream::connect(&path).context("Connecting to prompt helper")?;
            stream.write_all(bytes)?;
            stream.shutdown(Shutdown::Write)?;
            Ok(stream)
        };
        let mut notification = send(b"\x01Touch key")?;
        assert!(!prompts.answer(&tx).context("Receiving notification")?);
        assert!(rx.try_recv()?.answer.is_none());
        assert_eq!(notification.read(&mut [0])?, 0);
        let mut client = send(b"\x00Passphrase")?;
        assert!(prompts.answer(&tx)?);
        let question = rx.try_recv()?;
        assert_eq!(question.message, "Passphrase");
        assert!(prompts.answer(&tx)?);
        question.answer.unwrap().try_send("example".into()).unwrap();
        assert!(prompts.answer(&tx)?);
        let mut result = String::new();
        client.read_to_string(&mut result)?;
        assert_eq!(result, "example\n");
        Ok(())
    }
}
