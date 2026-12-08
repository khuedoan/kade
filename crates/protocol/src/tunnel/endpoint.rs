//! Explicit listener and destination addresses for foreground forwards.

use super::TargetError;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::num::NonZeroU16;
use std::path::Path;
use std::str::FromStr;

/// The largest encoded endpoint. A DNS name can take 253 bytes before the port.
pub const ENDPOINT_LIMIT: usize = 259;

/// An absolute path with no alternate spellings on the wire.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct UnixPath(String);

impl UnixPath {
    /// The path to pass to the local operating system.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }
}

impl FromStr for UnixPath {
    type Err = TargetError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        const UNIX_PATH_LIMIT: usize = 103;
        if value.len() > UNIX_PATH_LIMIT
            || value
                .bytes()
                .any(|byte| byte == b':' || byte.is_ascii_control())
            || !value
                .strip_prefix('/')
                .is_some_and(|tail| tail.split('/').all(|part| !matches!(part, "" | "." | "..")))
        {
            return Err(TargetError::UnixPath);
        }
        Ok(Self(value.to_owned()))
    }
}

impl fmt::Display for UnixPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A TCP address or an absolute Unix socket path.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Endpoint<Tcp> {
    /// An address for a TCP service.
    Tcp(Tcp),
    /// A filesystem path for a Unix stream socket.
    Unix(UnixPath),
}

/// An endpoint to connect to.
pub type Destination = Endpoint<TcpDestination>;
/// An endpoint to listen on.
pub type Bind = Endpoint<TcpBind>;

/// An OS-selected port and proof that the publisher assigned it.
#[derive(Clone, Copy)]
pub struct PortReceipt {
    port: NonZeroU16,
    signature: [u8; 64],
}

impl PortReceipt {
    /// Port and signature lengths on the wire.
    pub const LEN: usize = 66;

    /// Record a signed assignment.
    #[must_use]
    pub const fn new(port: NonZeroU16, signature: [u8; 64]) -> Self {
        Self { port, signature }
    }

    /// Decode an assignment with a nonzero port.
    #[must_use]
    pub fn decode(bytes: [u8; Self::LEN]) -> Option<Self> {
        let (port, signature) = bytes.split_at(2);
        Some(Self::new(
            NonZeroU16::new(u16::from_be_bytes(port.try_into().ok()?))?,
            signature.try_into().ok()?,
        ))
    }

    /// Encode the assignment.
    #[must_use]
    pub const fn encode(self) -> [u8; Self::LEN] {
        let mut bytes = [0; Self::LEN];
        let (port, signature) = bytes.split_at_mut(2);
        port.copy_from_slice(&self.port.get().to_be_bytes());
        signature.copy_from_slice(&self.signature);
        bytes
    }

    /// The OS-selected port.
    #[must_use]
    pub const fn port(self) -> NonZeroU16 {
        self.port
    }

    /// The publisher's signature.
    #[must_use]
    pub const fn signature(self) -> [u8; 64] {
        self.signature
    }
}

/// The operation on a granted reverse endpoint.
#[derive(Clone, Copy)]
pub enum ReverseListen {
    /// Bind the granted endpoint.
    Open,
    /// Reuse the previously assigned port on a port zero grant.
    Resume(PortReceipt),
}

impl ReverseListen {
    /// Operation byte for opening an endpoint.
    pub const OPEN: u8 = 0;
    /// Operation byte before a resume receipt.
    pub const RESUME: u8 = 1;

    /// Encode the complete admission request for the original grant.
    #[must_use]
    pub fn request(self, grant: &Bind) -> Vec<u8> {
        let mut request = grant.reverse_request();
        match self {
            Self::Open => request.push(Self::OPEN),
            Self::Resume(receipt) => {
                request.push(Self::RESUME);
                request.extend_from_slice(&receipt.encode());
            }
        }
        request
    }
}

/// An admitted reverse endpoint's bind result.
pub struct ReverseStatus;

impl ReverseStatus {
    /// The listener is ready. Port zero responses then send a receipt.
    pub const BOUND: u8 = 0;
    /// A listener or filesystem entry already uses the address.
    pub const IN_USE: u8 = 1;
}

impl<Tcp: FromStr<Err = TargetError>> FromStr for Endpoint<Tcp> {
    type Err = TargetError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.starts_with('/') {
            return Ok(Self::Unix(value.parse()?));
        }
        Ok(Self::Tcp(value.parse()?))
    }
}

impl<Tcp: fmt::Display> fmt::Display for Endpoint<Tcp> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(tcp) => tcp.fmt(f),
            Self::Unix(path) => path.fmt(f),
        }
    }
}

impl<Tcp: fmt::Display> Endpoint<Tcp> {
    pub(super) fn request(&self, service: u8) -> Vec<u8> {
        let text = self.to_string();
        let len = u16::try_from(text.len()).expect("validated endpoints fit in two bytes");
        [&[service], len.to_be_bytes().as_slice(), text.as_bytes()].concat()
    }
}

/// A numeric listener address. Port zero requests a port from the OS.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TcpBind(SocketAddr);

impl TcpBind {
    /// Get the requested address.
    #[must_use]
    pub const fn address(self) -> SocketAddr {
        self.0
    }

    /// Set the actual port once the OS has bound the listener.
    #[must_use]
    pub const fn with_port(mut self, port: NonZeroU16) -> Self {
        self.0.set_port(port.get());
        self
    }
}

impl FromStr for TcpBind {
    type Err = TargetError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let address = if value.bytes().all(|byte| byte.is_ascii_digit()) {
            SocketAddr::from((Ipv4Addr::LOCALHOST, value.parse::<u16>()?))
        } else if let Some(port) = value.strip_prefix("*:") {
            SocketAddr::from((Ipv4Addr::UNSPECIFIED, port.parse::<u16>()?))
        } else {
            value.parse().map_err(|_| TargetError::Bind)?
        };
        Ok(Self(address))
    }
}

impl fmt::Display for TcpBind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A host and a nonzero TCP port.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct TcpDestination {
    host: TcpHost,
    port: NonZeroU16,
}

/// A numeric address or a validated DNS name.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum TcpHost {
    /// Connect to this numeric address.
    Ip(IpAddr),
    /// Resolve this DNS name.
    Name(Box<str>),
}

impl TcpDestination {
    /// A local IPv4 loopback destination.
    #[must_use]
    pub const fn loopback(port: NonZeroU16) -> Self {
        Self {
            host: TcpHost::Ip(IpAddr::V4(Ipv4Addr::LOCALHOST)),
            port,
        }
    }

    /// The requested host.
    #[must_use]
    pub const fn host(&self) -> &TcpHost {
        &self.host
    }

    /// The destination port.
    #[must_use]
    pub const fn port(&self) -> NonZeroU16 {
        self.port
    }
}

impl FromStr for TcpDestination {
    type Err = TargetError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (host, port) = value.rsplit_once(':').ok_or(TargetError::Destination)?;
        let port = port.parse()?;
        let host = if let Some(ip) = host.strip_prefix('[').and_then(|ip| ip.strip_suffix(']')) {
            TcpHost::Ip(IpAddr::V6(
                ip.parse().map_err(|_| TargetError::Destination)?,
            ))
        } else if let Ok(ip) = host.parse::<Ipv4Addr>() {
            TcpHost::Ip(IpAddr::V4(ip))
        } else if dns_name(host) {
            TcpHost::Name(host.to_ascii_lowercase().into())
        } else {
            return Err(TargetError::Destination);
        };
        if matches!(host, TcpHost::Ip(ip) if ip.is_unspecified() || ip.is_multicast()) {
            return Err(TargetError::Destination);
        }
        Ok(Self { host, port })
    }
}

fn dns_name(value: &str) -> bool {
    let name = value.strip_suffix('.').unwrap_or(value);
    value.len() <= 253
        && name.bytes().any(|b| b.is_ascii_alphabetic())
        && name.split('.').all(|part| {
            part.len() <= 63
                && part
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && part
                    .as_bytes()
                    .last()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

impl fmt::Display for TcpDestination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let port = self.port;
        match &self.host {
            TcpHost::Ip(ip) => SocketAddr::new(*ip, port.get()).fmt(f),
            TcpHost::Name(name) => write!(f, "{name}:{port}"),
        }
    }
}
