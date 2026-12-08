//! Service identifiers and connection requests for port and socket forwarding.

mod endpoint;

pub use endpoint::{
    Bind, Destination, ENDPOINT_LIMIT, Endpoint, PortReceipt, ReverseListen, ReverseStatus,
    TcpBind, TcpDestination, TcpHost, UnixPath,
};
use std::fmt;
use std::num::{NonZeroU16, ParseIntError};
use std::str::FromStr;
use thiserror::Error;

/// Invalid destination for a forwarded connection.
#[derive(Debug, Error)]
pub enum TargetError {
    /// The socket name is not a bounded identifier.
    #[error(
        "Enter a socket name of up to {SOCKET_NAME_LIMIT} letters, digits, dashes or underscores, starting with a letter"
    )]
    Socket,
    /// A decimal string must name a nonzero TCP port.
    #[error("Enter a TCP port from 1 to 65535")]
    Port(#[from] ParseIntError),
    /// A TCP destination needs an explicit host and nonzero port.
    #[error("Use HOST:PORT or [IPv6]:PORT for a TCP destination")]
    Destination,
    /// Bind addresses are numeric or loopback by default.
    #[error("Use PORT, IP:PORT, [IPv6]:PORT, or *:PORT for a TCP listener")]
    Bind,
    /// Unix socket paths must be absolute and unambiguous.
    #[error("Use an absolute Unix socket path of up to 103 bytes with no colon or dot components")]
    UnixPath,
}

/// Open a stream to a TCP port on the host.
pub const TCP_SERVICE: u8 = 4;
/// Open a stream to a named socket on the host.
pub const SOCKET_SERVICE: u8 = 7;
/// Ask the host to accept TCP connections for the client.
pub const REVERSE_SERVICE: u8 = 8;
/// Forward the SSH agent from the client to the host.
pub const SSH_AGENT_SERVICE: u8 = 11;
/// Ask the host to accept connections on a named socket for the client.
pub const REVERSE_SOCKET_SERVICE: u8 = 12;

/// Connect to an explicit destination on the host.
pub const DIAL_ENDPOINT_SERVICE: u8 = 14;
/// Check a destination grant without contacting the service.
pub const CHECK_ENDPOINT_SERVICE: u8 = 15;
/// Listen or resume at an explicit address on the host. Tag 16 used an older format.
pub const REVERSE_ENDPOINT_SERVICE: u8 = 17;

impl Destination {
    /// Encode a request to connect to this destination.
    #[must_use]
    pub fn dial_request(&self) -> Vec<u8> {
        self.request(DIAL_ENDPOINT_SERVICE)
    }

    /// Encode a request to check permission to connect to this destination.
    #[must_use]
    pub fn check_request(&self) -> Vec<u8> {
        self.request(CHECK_ENDPOINT_SERVICE)
    }
}

impl Bind {
    /// Encode the callback prefix for connections accepted at this endpoint.
    #[must_use]
    pub fn reverse_request(&self) -> Vec<u8> {
        self.request(REVERSE_ENDPOINT_SERVICE)
    }
}

/// File name used to expose the forwarded agent to shells.
pub const SSH_AGENT_SOCKET: &str = "ssh-agent.sock";
/// Maximum length of a socket name in ASCII bytes.
pub const SOCKET_NAME_LIMIT: usize = 32;

/// A TCP listener discovered on the host.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Deserialize, serde::Serialize)]
pub struct Listener {
    /// Local port on which the process listens.
    pub port: NonZeroU16,
    /// Process ID on the host.
    pub pid: u32,
    /// Process name for the port list.
    pub process: String,
}

impl Listener {
    /// Maximum number of listening sockets reported for one pane.
    pub const LIMIT: usize = 64;
    /// Maximum characters from the process name.
    pub const NAME_LIMIT: usize = 15;
}

/// An ASCII identifier that starts with a letter and cannot contain a path separator.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SocketName(String);

impl SocketName {
    fn request(&self, service: u8) -> Vec<u8> {
        let name = self.0.as_bytes();
        let mut request = Vec::with_capacity(name.len() + 2);
        let len = u8::try_from(name.len()).expect("validated socket names fit in one byte");
        request.extend([service, len]);
        request.extend(name);
        request
    }

    /// Encode the service, name length and socket name for a reverse connection.
    #[must_use]
    pub fn reverse_request(&self) -> Vec<u8> {
        self.request(REVERSE_SOCKET_SERVICE)
    }
}

impl FromStr for SocketName {
    type Err = TargetError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.len() > SOCKET_NAME_LIMIT
            || !value
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(TargetError::Socket);
        }
        Ok(Self(value.into()))
    }
}

impl fmt::Display for SocketName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A decimal port number or a socket name entered in the forwarding prompt.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Target {
    /// Connect to a nonzero TCP port.
    Tcp(NonZeroU16),
    /// Connect to a socket by name.
    Socket(SocketName),
}

impl FromStr for Target {
    type Err = TargetError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Ok(Self::Tcp(value.parse()?));
        }
        Ok(Self::Socket(value.parse()?))
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(port) => port.fmt(f),
            Self::Socket(name) => name.fmt(f),
        }
    }
}

impl Target {
    /// Encode the service and destination for a connection to the host.
    #[must_use]
    pub fn request(&self) -> Vec<u8> {
        match self {
            Self::Tcp(port) => {
                let [high, low] = port.get().to_be_bytes();
                vec![TCP_SERVICE, high, low]
            }
            Self::Socket(name) => name.request(SOCKET_SERVICE),
        }
    }
}

/// Encode the reverse TCP service and the port in network byte order.
#[must_use]
pub const fn reverse_request(port: NonZeroU16) -> [u8; 3] {
    let [high, low] = port.get().to_be_bytes();
    [REVERSE_SERVICE, high, low]
}
