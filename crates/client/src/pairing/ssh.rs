//! Authorize one device with OpenSSH, then close SSH before dialing the host.

mod askpass;

pub use askpass::helper;
use async_channel::Sender;
use kade_transport::iroh::{EndpointId, address};
use kade_transport::policy::{DevicePolicy, Feature};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Seek as _};
use std::net::Ipv6Addr;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{result, thread};

/// SSH could not authorize the current device.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An SSH stream or its private prompt channel failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// OpenSSH did not start.
    #[error("Install OpenSSH to connect to this host.")]
    Start(#[source] io::Error),
    /// The helper returned an invalid address.
    #[error("SSH did not return a valid host identity.")]
    Address(#[from] address::Error),
    /// The port is missing or outside the TCP port range.
    #[error("Invalid SSH port")]
    Port,
    /// The destination is not a single SSH login.
    #[error("Enter an SSH host, user@host, or ssh://user@host:port.")]
    Destination,
    /// The caller dismissed the connection or the SSH prompt.
    #[error("Connection canceled")]
    Canceled,
    /// The prompt is missing or exceeds the input limit.
    #[error("Invalid SSH prompt")]
    Prompt,
    /// The remote shell could not find Kade.
    #[error("Install Kade with server install over SSH or put kade on the remote PATH.")]
    Missing,
    /// SSH could not establish the login.
    #[error("SSH failed. Check the host name, host key and login.")]
    Login,
    /// The remote command failed.
    #[error("Could not start Kade. Check the remote Kade version and XDG_RUNTIME_DIR.")]
    Remote,
    /// The login did not complete in time.
    #[error("SSH timed out")]
    Timeout,
    /// The SSH process wrote more than one host address.
    #[error("Unexpected SSH output")]
    Output,
}

/// Shell definitions for the Linux account's private executable and PATH fallback.
pub const REMOTE_EXECUTABLE: &str = include_str!("ssh/executable.sh");

type Result<T> = result::Result<T, Error>;

/// A notice or a request for one line of input from OpenSSH.
pub struct Question {
    /// Prompt text for the user.
    pub message: String,
    /// Send one answer for a question. Notices have no reply channel.
    pub answer: Option<Sender<String>>,
}

/// How OpenSSH writes diagnostic output outside of the prompt channel.
#[derive(Clone, Copy)]
pub enum Diagnostics {
    /// Inherit standard error.
    Inherit,
    /// Discard standard error.
    Suppress,
}

/// Validate the login and return its host alias without a user or port.
///
/// # Errors
/// Rejects options, shell commands, Kade credentials and invalid SSH destinations.
pub fn destination(input: &str) -> Result<&str> {
    let address = if let Some(uri) = input.strip_prefix("ssh://") {
        if let Some((address, port)) = uri.rsplit_once(':')
            && !port.ends_with(']')
        {
            if !port.parse::<u16>().is_ok_and(|p| p > 0) {
                return Err(Error::Port);
            }
            address
        } else {
            uri
        }
    } else {
        input
    };
    let valid = |part: &str| {
        !part.is_empty()
            && !part.starts_with('-')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    let (user, host) = address
        .split_once('@')
        .map_or((None, address), |(user, host)| (Some(user), host));
    let ipv6 = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .is_some_and(|s| s.parse::<Ipv6Addr>().is_ok());
    if !(input.len() <= 512
        && !address::contains_ticket(input)
        && !address::is_host_key(input)
        && user.is_none_or(valid)
        && (valid(host) || ipv6))
    {
        return Err(Error::Destination);
    }
    Ok(if ipv6 { &host[1..host.len() - 1] } else { host })
}

pub(crate) fn authorize(
    input: &str,
    id: EndpointId,
    questions: Option<&Sender<Question>>,
    diagnostics: Diagnostics,
) -> Result<address::Target> {
    destination(input)?;
    let policy = DevicePolicy::load()?;
    policy.require(Feature::RemoteAccess)?;
    policy.require(Feature::Pairing)?;
    let mut output = tempfile::tempfile()?;
    let mut ssh = Command::new("ssh");
    ssh.args([
        "-T",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ForwardX11=no",
        "-o",
        "ConnectTimeout=15",
        "-o",
        "ControlPath=none",
        "--",
        input,
    ])
    .arg(format!(
        "{REMOTE_EXECUTABLE}\
if [ \"$(uname -s)\" = Linux ]; then
    export XDG_RUNTIME_DIR=\"${{XDG_RUNTIME_DIR:-/run/user/$(id -u)}}\"
    case \"${{HOME:-}}\" in
        /*) use_existing_binary || exit $? ;;
        *) binary=kade ;;
    esac
else
    binary=kade
fi
exec \"$binary\" peer bootstrap {id}"
    ))
    .stdin(Stdio::null())
    .stdout(output.try_clone()?);
    if questions.is_some() || matches!(diagnostics, Diagnostics::Suppress) {
        ssh.stderr(Stdio::null());
    }
    let mut prompts = questions
        .map(|_| askpass::Prompts::prepare(&mut ssh))
        .transpose()?;
    let mut child = ssh.spawn().map_err(Error::Start)?;
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut deadline = deadline;
    let result = (|| {
        loop {
            if questions.is_some_and(Sender::is_closed) {
                return Err(Error::Canceled);
            }
            if let Some(status) = child.try_wait()? {
                match status.code() {
                    Some(0) => break,
                    Some(127) => return Err(Error::Missing),
                    Some(255) => return Err(Error::Login),
                    _ => return Err(Error::Remote),
                }
            }
            if Instant::now() >= deadline {
                return Err(Error::Timeout);
            }
            check_size(&output)?;
            if let (Some(prompts), Some(questions)) = (&mut prompts, questions)
                && prompts.answer(questions)?
            {
                deadline = Instant::now() + Duration::from_secs(60);
            }
            thread::sleep(Duration::from_millis(40));
        }
        check_size(&output)?;
        output.rewind()?;
        reply(BufReader::new(output))
    })();
    if result.is_err() {
        drop(child.kill());
        drop(child.wait());
    }
    result
}

fn check_size(file: &File) -> Result<()> {
    if file.metadata()?.len() > (address::MAX_TICKET_LEN + 2) as u64 {
        return Err(Error::Output);
    }
    Ok(())
}

fn reply(mut input: impl BufRead) -> Result<address::Target> {
    let text = address::read_ticket(&mut input)?;
    let target = address::connection(&text)?;
    if target.token.is_some() || !input.fill_buf()?.is_empty() {
        return Err(Error::Output);
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_cannot_request_another_pairing() {
        use iroh::{EndpointAddr, SecretKey};

        let addr = EndpointAddr::new(SecretKey::generate().public());
        let invite = address::bootstrap(&addr, Some(&[0; 32])).unwrap();
        assert!(matches!(reply(invite.as_bytes()), Err(Error::Output)));
    }

    #[test]
    fn bootstrap_returns_one_public_address() {
        let key = "5866666666666666666666666666666666666666666666666666666666666666";
        for ending in ["", "\n", "\r\n"] {
            let host = reply(format!("{key}{ending}").as_bytes()).unwrap();
            assert_eq!(host.addr.id.to_string(), key);
            assert!(host.token.is_none());
        }
        assert!(matches!(
            reply(format!("{key}\nsecond line").as_bytes()),
            Err(Error::Output)
        ));
    }

    #[test]
    fn ssh_destinations_keep_alias_case_and_reject_commands() {
        for host in [
            "BuildBox",
            "demo@atlas",
            "ssh://me@atlas:2222",
            "ssh://[::1]:22",
        ] {
            assert!(destination(host).is_ok(), "{host}");
        }
        for host in [
            "",
            "-V",
            "5866666666666666666666666666666666666666666666666666666666666666",
            "sam@kadepair1.example",
            "-oProxyCommand=x",
            "a@-b",
            "u@@host",
            "ssh://:22",
            "ssh://x:0",
            "ssh://x:65536",
            "a;b",
            "x y",
            "x\ny",
            "ssh://user:password@host",
            "x/path",
        ] {
            assert!(destination(host).is_err(), "{host}");
        }
    }
}
