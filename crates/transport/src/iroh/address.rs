//! A public host address can be saved. A pairing invitation also contains a single-use token.

use data_encoding::{BASE64URL_NOPAD, DecodeError};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use std::io::BufRead;
use std::net::SocketAddr;
use std::{io, result};
use thiserror::Error;

/// An address or invitation cannot be used for the requested connection.
#[derive(Debug, Error)]
pub enum Error {
    /// The encoded address exceeds the input limit.
    #[error("Host address too large")]
    TooLong,
    /// A private address must carry at least one route.
    #[error("No route to this host")]
    NoRoute,
    /// The address contains too many routes.
    #[error("Invalid host address count")]
    Routes,
    /// Kade accepts only IP and relay routes.
    #[error("Unsupported host address")]
    Unsupported,
    /// The decoded address is not a record.
    #[error("Invalid host address")]
    Invalid,
    /// The supplied key is invalid.
    #[error("Invalid Kade host public key")]
    Key(#[from] iroh::KeyParsingError),
    /// The address is for a different pairing method.
    #[error("Wrong Kade address type")]
    Kind,
    /// A pairing token must contain exactly 32 bytes.
    #[error("Invalid pairing token length")]
    Token,
    /// A public address cannot contain a pairing token. Each invitation needs one.
    #[error("Invalid pairing invitation")]
    Invitation,
    /// Temporary hints require public discovery and a bounded address list.
    #[error("Invalid address hints")]
    Hints,
    /// The address or its token cannot be decoded.
    #[error("Invalid address encoding")]
    Base64(#[from] DecodeError),
    /// The address record has invalid data.
    #[error("Invalid address data")]
    Json(#[from] serde_json::Error),
    /// The input stream failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

type Result<T> = result::Result<T, Error>;

/// How the publisher approves a new device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvitationMode {
    /// Accept the first device that presents the invitation.
    Automatic,
    /// Wait for the owner to confirm a code for this connection.
    Confirm,
}

/// Maximum encoded ticket length in bytes, excluding the line ending.
pub const MAX_TICKET_LEN: usize = 16_384;

const PUBLIC: &str = "kade1.";
const AUTOMATIC: &str = "kadepair1.";
const CONFIRM: &str = "kadepair2.";
const MAX_HINTS: usize = 8;

/// Recognize even incomplete or misplaced Kade credentials in editable text.
/// Never send a field containing an invitation to an SSH subprocess.
#[must_use]
pub fn contains_ticket(text: &str) -> bool {
    [PUBLIC, AUTOMATIC, CONFIRM]
        .iter()
        .any(|prefix| text.contains(prefix))
}

/// Read one line and trim whitespace after checking its byte count.
///
/// # Errors
/// Fails if the line is too long or cannot be read as UTF-8.
pub fn read_ticket(input: impl BufRead) -> Result<String> {
    let mut text = String::new();
    input
        .take((MAX_TICKET_LEN + 2) as u64)
        .read_line(&mut text)?;

    let line = text.strip_suffix('\n').unwrap_or(&text);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.len() > MAX_TICKET_LEN {
        return Err(Error::TooLong);
    }
    Ok(line.trim().to_owned())
}

/// A bare endpoint ID requests public discovery. Explicit routes stay private.
#[must_use]
pub fn is_host_key(text: &str) -> bool {
    text.parse::<EndpointId>().is_ok()
}

/// Return the public key alone if discovery has a relay to publish.
/// Include explicit routes for direct or private networks.
///
/// # Errors
/// Fails if the host has no route and cannot publish one.
pub(super) fn advertised(endpoint: &Endpoint, discoverable: bool) -> Result<EndpointAddr> {
    let address = endpoint.addr();
    if discoverable && address.relay_urls().next().is_some() {
        return Ok(EndpointAddr::new(endpoint.id()));
    }
    if address.addrs.is_empty() {
        return Err(Error::NoRoute);
    }
    Ok(address)
}

fn validate(addr: &EndpointAddr) -> Result<()> {
    if addr.addrs.len() > 64 {
        return Err(Error::Routes);
    }
    if !addr.addrs.iter().all(|a| a.is_ip() || a.is_relay()) {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn encode(
    addr: &EndpointAddr,
    version: &str,
    token: Option<&[u8; 32]>,
    hints: &[SocketAddr],
) -> Result<String> {
    validate(addr)?;

    let mut value = serde_json::to_value(addr)?;
    if let Some(token) = token {
        value["invite"] = BASE64URL_NOPAD.encode(token).into();
    }
    if !hints.is_empty() {
        value["hints"] = serde_json::to_value(hints)?;
    }
    let bytes = serde_json::to_vec(&value)?;

    let text = format!("{version}{}", BASE64URL_NOPAD.encode(&bytes));
    if text.len() > MAX_TICKET_LEN {
        return Err(Error::TooLong);
    }
    Ok(text)
}

/// Encode the host public key and current route hints for out-of-band exchange.
///
/// # Errors
/// Fails if the route list is unsupported or too large, or if encoding fails.
pub fn ticket(addr: &EndpointAddr) -> Result<String> {
    if addr.addrs.is_empty() {
        return Ok(addr.id.to_string());
    }
    encode(addr, PUBLIC, None, &[])
}

/// Save local dialing hints without restricting discovery to today's addresses.
///
/// # Errors
/// Rejects an explicit route mixed with hints, too many hints or an oversized record.
pub fn ticket_with_hints(addr: &EndpointAddr, hints: &[SocketAddr]) -> Result<String> {
    if hints.is_empty() {
        return ticket(addr);
    }
    if !addr.addrs.is_empty() || hints.len() > MAX_HINTS {
        return Err(Error::Hints);
    }
    encode(addr, PUBLIC, None, hints)
}

/// Include a one-time secret in a private invitation.
///
/// # Errors
/// Fails if the address cannot be encoded.
pub fn invitation(addr: &EndpointAddr, token: &[u8; 32], mode: InvitationMode) -> Result<String> {
    let version = match mode {
        InvitationMode::Automatic => AUTOMATIC,
        InvitationMode::Confirm => CONFIRM,
    };
    encode(addr, version, Some(token), &[])
}

/// Supply temporary dialing hints without pinning a private route.
///
/// # Errors
/// Fails if the address cannot be encoded.
pub fn bootstrap(addr: &EndpointAddr, token: Option<&[u8; 32]>) -> Result<String> {
    let hints: Vec<_> = addr.ip_addrs().copied().take(MAX_HINTS).collect();
    if token.is_none() && hints.is_empty() {
        return Ok(addr.id.to_string());
    }
    let version = if token.is_some() { AUTOMATIC } else { PUBLIC };
    encode(&EndpointAddr::new(addr.id), version, token, &hints)
}

/// Decoded route with an optional single-use invitation.
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub struct Target {
    /// Public key and any explicit route restrictions.
    pub addr: EndpointAddr,
    /// One-time secret for pairing, absent for ordinary connections.
    pub token: Option<[u8; 32]>,
    /// Optional initial addresses. These do not restrict discovery.
    pub hints: Vec<SocketAddr>,
}

fn decode(text: &str, version: &str) -> Result<Target> {
    if text.len() > MAX_TICKET_LEN {
        return Err(Error::TooLong);
    }
    if version == PUBLIC && !text.starts_with(PUBLIC) {
        let id = text.parse::<EndpointId>()?;
        return Ok(Target {
            addr: EndpointAddr::new(id),
            token: None,
            hints: vec![],
        });
    }
    let encoded = text.strip_prefix(version).ok_or(Error::Kind)?;

    let mut value: serde_json::Value =
        serde_json::from_slice(&BASE64URL_NOPAD.decode(encoded.as_bytes())?)?;
    let fields = value.as_object_mut().ok_or(Error::Invalid)?;
    let invite = fields.remove("invite");

    let token = match (version, invite) {
        (PUBLIC, None) => None,
        (AUTOMATIC | CONFIRM, Some(serde_json::Value::String(text))) => {
            let bytes = BASE64URL_NOPAD.decode(text.as_bytes())?;
            Some(bytes.try_into().map_err(|_| Error::Token)?)
        }
        _ => return Err(Error::Invitation),
    };

    let hints: Vec<SocketAddr> = match fields.remove("hints") {
        Some(raw) => {
            let hints: Vec<SocketAddr> = serde_json::from_value(raw)?;
            if version == CONFIRM || !(1..=MAX_HINTS).contains(&hints.len()) {
                return Err(Error::Hints);
            }
            hints
        }
        None => Vec::new(),
    };
    let addr: EndpointAddr = serde_json::from_value(value)?;
    if !hints.is_empty() && !addr.addrs.is_empty() {
        return Err(Error::Hints);
    }
    validate(&addr)?;
    if version == PUBLIC && addr.addrs.is_empty() && hints.is_empty() {
        return Err(Error::NoRoute);
    }
    Ok(Target { addr, token, hints })
}

/// Extract the host public key from a saved ticket.
///
/// # Errors
/// Fails on an invalid public ticket or a pairing invitation.
pub fn public_id(text: &str) -> Result<String> {
    Ok(decode(text, PUBLIC)?.addr.id.to_string())
}

/// Decode a public address or an automatic invitation.
///
/// # Errors
/// Rejects malformed addresses and invitations for a different pairing mode.
pub fn connection(text: &str) -> Result<Target> {
    let version = if text.starts_with(AUTOMATIC) {
        AUTOMATIC
    } else {
        PUBLIC
    };
    decode(text, version)
}

/// Return true only for a well-formed automatic pairing invitation.
#[must_use]
pub fn is_invitation(text: &str) -> bool {
    decode(text, AUTOMATIC).is_ok()
}

/// Get the host address and discard any automatic pairing token.
///
/// # Errors
/// Fails if the text is neither a public ticket nor an automatic invitation.
pub fn parse_ticket(text: &str) -> Result<EndpointAddr> {
    Ok(connection(text)?.addr)
}

/// Require an invitation that uses a comparison code.
///
/// # Errors
/// Rejects malformed addresses and invitations for a different pairing mode.
pub fn confirmation(text: &str) -> Result<(EndpointAddr, [u8; 32])> {
    let Target { addr, token, .. } = decode(text, CONFIRM)?;
    Ok((addr, token.ok_or(Error::Invitation)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use iroh::SecretKey;

    #[test]
    fn ticket_limit_excludes_one_line_ending() -> Result<()> {
        let full = "a".repeat(MAX_TICKET_LEN);

        for ending in ["", "\n", "\r\n"] {
            assert_eq!(read_ticket(format!("{full}{ending}").as_bytes())?, full);
            assert!(matches!(
                read_ticket(format!("{full}b{ending}").as_bytes()),
                Err(Error::TooLong)
            ));
        }

        Ok(())
    }

    #[test]
    fn bare_keys_use_discovery_and_explicit_routes_stay_private() {
        let mut addr = EndpointAddr::new(SecretKey::generate().public());
        let key = addr.id.to_string();
        assert!(is_host_key(&key));
        assert_eq!(ticket(&addr).unwrap(), key);
        assert_eq!(
            connection(&key).unwrap(),
            Target {
                addr: addr.clone(),
                token: None,
                hints: vec![]
            }
        );
        assert_eq!(public_id(&key).unwrap(), key);

        for port in 1..=64 {
            addr = addr.with_ip_addr(([127, 0, 0, 1], port).into());
        }

        assert_eq!(parse_ticket(&ticket(&addr).unwrap()).unwrap(), addr);
        ticket(&addr.with_ip_addr(([127, 0, 0, 1], 65).into())).unwrap_err();
    }

    #[test]
    fn bootstrap_hints_are_for_dialing_only() -> Result<()> {
        let id = SecretKey::generate().public();
        let ip = "192.168.1.2:4000".parse()?;
        let address = EndpointAddr::new(id).with_ip_addr(ip);
        for token in [None, Some([7; 32])] {
            let text = bootstrap(&address, token.as_ref())?;
            let Target {
                addr: target,
                token: invite,
                hints,
            } = connection(&text)?;
            assert_eq!(hints, [ip]);
            assert_eq!(invite, token);
            assert_eq!(ticket(&target)?, id.to_string());
            let local = connection(&ticket_with_hints(&target, &hints)?)?;
            assert_eq!(local.addr, target);
            assert_eq!(local.hints, [ip]);
            assert_eq!(local.token, None);
            assert_eq!(ticket(&local.addr)?, id.to_string());
        }
        ticket_with_hints(&address, &[ip]).unwrap_err();
        ticket_with_hints(&EndpointAddr::new(id), &[ip; MAX_HINTS + 1]).unwrap_err();
        Ok(())
    }

    #[test]
    fn only_public_tickets_can_be_saved() -> Result<()> {
        let addr = EndpointAddr::new(SecretKey::generate().public())
            .with_ip_addr(([127, 0, 0, 1], 8080).into());
        let public = ticket(&addr)?;
        let automatic = invitation(&addr, &[1; 32], InvitationMode::Automatic)?;
        let confirmed = invitation(&addr, &[2; 32], InvitationMode::Confirm)?;

        assert_eq!(public_id(&public)?, addr.id.to_string());
        assert_eq!(
            connection(&public)?,
            Target {
                addr: addr.clone(),
                token: None,
                hints: vec![]
            }
        );
        assert_eq!(
            connection(&automatic)?,
            Target {
                addr: addr.clone(),
                token: Some([1; 32]),
                hints: vec![]
            }
        );
        assert_eq!(confirmation(&confirmed)?, (addr, [2; 32]));

        confirmation(&public).unwrap_err();
        confirmation(&automatic).unwrap_err();
        connection(&confirmed).unwrap_err();
        public_id(&automatic).unwrap_err();
        public_id(&confirmed).unwrap_err();

        public_id(&automatic.replace(AUTOMATIC, PUBLIC)).unwrap_err();
        confirmation(&public.replace(PUBLIC, CONFIRM)).unwrap_err();

        Ok(())
    }
}
