use super::{
    ATTACH, BlockId, BootId, PLAIN_ATTACH, ProcessId, ProcessRef, RESUME, ResumeRequest,
    TerminalError, WATCH,
};
use std::num::NonZeroU128;

/// Addressed attachment envelope.
pub const BOUND: u8 = 0xe1;

/// The transport has read the opening response but the viewer has not accepted it.
#[derive(Debug, Eq, PartialEq)]
pub struct PendingAttachment {
    /// Identity confirmed by the host.
    pub process: ProcessRef,
    /// First frame to check before the viewer can send input.
    pub first: (u8, Vec<u8>),
}

/// A first lookup or a reconnect to a known terminal.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Address {
    /// Discover the address of the selected terminal.
    #[default]
    Lookup,
    /// Require the same host boot and process.
    Bound(ProcessRef),
}

impl Address {
    /// Select a terminal for a fresh view.
    #[must_use]
    pub const fn open(self, mode: AttachMode, name: &str) -> AttachRequest<'_> {
        AttachRequest::Open {
            address: self,
            mode,
            name,
        }
    }

    /// Encode three nonzero identifiers in network order.
    #[must_use]
    pub fn encode(block: ProcessRef) -> [u8; 48] {
        let mut bytes = [0; 48];
        bytes[..16].copy_from_slice(&block.boot.0.get().to_be_bytes());
        bytes[16..32].copy_from_slice(&block.block.0.get().to_be_bytes());
        bytes[32..].copy_from_slice(&block.process.0.get().to_be_bytes());
        bytes
    }

    /// Read a terminal address returned by the host.
    ///
    /// # Errors
    /// Reject malformed or zero identifiers.
    pub fn decode(bytes: &[u8]) -> Result<ProcessRef, TerminalError> {
        let (&[boot, block, process], []) = bytes.as_chunks::<16>() else {
            return Err(TerminalError::Address);
        };
        let id = |bytes| NonZeroU128::new(u128::from_be_bytes(bytes)).ok_or(TerminalError::Address);
        Ok(ProcessRef {
            boot: BootId(id(boot)?),
            block: BlockId(id(block)?),
            process: ProcessId(id(process)?),
        })
    }

    /// Check all identifiers before creating a viewer or releasing input.
    ///
    /// # Errors
    /// Reject a replacement shell even when its name is unchanged.
    pub fn check(self, actual: ProcessRef) -> Result<(), TerminalError> {
        if let Self::Bound(expected) = self
            && expected != actual
        {
            return Err(TerminalError::Replaced);
        }
        Ok(())
    }
}

/// How a new viewer draws the terminal and participates in automatic focus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachMode {
    /// Draw the terminal replica and request focus.
    Active,
    /// Draw the terminal replica without changing focus.
    Watch,
    /// Send VT output to an ordinary terminal.
    Plain,
}

/// A fresh viewer can select by name. Replay requires the original process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachRequest<'a> {
    /// Start a new screen or plain VT stream.
    Open {
        /// Discover the process or check a previous binding.
        address: Address,
        /// Terminal name inside the host.
        name: &'a str,
        /// Initial display and focus behavior.
        mode: AttachMode,
    },
    /// Resume a complete replica on exactly one terminal.
    Resume {
        /// Process that produced the saved cursor.
        process: ProcessRef,
        /// Saved replay boundary and focus behavior.
        request: ResumeRequest<'a>,
    },
}

impl<'a> AttachRequest<'a> {
    /// The process identity to verify before installing the writer.
    #[must_use]
    pub const fn address(self) -> Address {
        match self {
            Self::Open { address, .. } => address,
            Self::Resume { process, .. } => Address::Bound(process),
        }
    }

    /// The terminal name in this host.
    #[must_use]
    pub const fn name(self) -> &'a str {
        match self {
            Self::Open { name, .. } => name,
            Self::Resume { request, .. } => request.name,
        }
    }

    /// Encode the operation, address and operation-specific payload.
    #[must_use]
    pub fn encode(self) -> Vec<u8> {
        let op = match self {
            Self::Open { mode, .. } => match mode {
                AttachMode::Active => ATTACH,
                AttachMode::Watch => WATCH,
                AttachMode::Plain => PLAIN_ATTACH,
            },
            Self::Resume { .. } => RESUME,
        };
        let mut bytes = vec![op];
        match self.address() {
            Address::Lookup => bytes.push(0),
            Address::Bound(process) => {
                bytes.push(1);
                bytes.extend(Address::encode(process));
            }
        }
        match self {
            Self::Open { name, .. } => bytes.extend(name.as_bytes()),
            Self::Resume { request, .. } => request.encode_into(&mut bytes),
        }
        bytes
    }

    /// Decode the whole envelope before the server looks up a terminal.
    ///
    /// # Errors
    /// Reject malformed addresses, modes, names and unbound replay requests.
    pub fn decode(bytes: &'a [u8]) -> Result<Self, TerminalError> {
        let [op, flag, payload @ ..] = bytes else {
            return Err(TerminalError::Attachment);
        };
        let (address, body) = match flag {
            0 => (Address::Lookup, payload),
            1 => {
                let (id, body) = payload
                    .split_first_chunk::<48>()
                    .ok_or(TerminalError::Address)?;
                (Address::Bound(Address::decode(id)?), body)
            }
            _ => return Err(TerminalError::Attachment),
        };
        let mode = match *op {
            ATTACH => AttachMode::Active,
            WATCH => AttachMode::Watch,
            PLAIN_ATTACH => AttachMode::Plain,
            RESUME => {
                let Address::Bound(process) = address else {
                    return Err(TerminalError::Attachment);
                };
                return Ok(Self::Resume {
                    process,
                    request: ResumeRequest::decode(body)?,
                });
            }
            _ => return Err(TerminalError::Attachment),
        };
        Ok(Self::Open {
            address,
            mode,
            name: str::from_utf8(body)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Address, AttachMode, AttachRequest, BOUND, RESUME, WATCH};
    use crate::terminal::{FocusMode, GridSize, Position, ResumeRequest};

    #[test]
    fn fresh_and_resumed_viewers_keep_the_wire_format() {
        let process = Address::decode(&[1; 48]).unwrap();
        for (mode, op) in [
            (AttachMode::Plain, b'a'),
            (AttachMode::Active, b'D'),
            (AttachMode::Watch, b'F'),
        ] {
            for address in [Address::Lookup, Address::Bound(process)] {
                let request = AttachRequest::Open {
                    address,
                    mode,
                    name: "main",
                };
                let mut wire = vec![op, u8::from(address != Address::Lookup)];
                if address != Address::Lookup {
                    wire.extend([1; 48]);
                }
                wire.extend(b"main");
                assert_eq!(request.encode(), wire);
                assert_eq!(AttachRequest::decode(&wire).unwrap(), request);
            }
        }
        let position = Position::new([2; 16], 3);
        for mode in [FocusMode::Watch, FocusMode::Active] {
            let request = AttachRequest::Resume {
                process,
                request: ResumeRequest {
                    name: "main",
                    position,
                    mode,
                },
            };
            let mut wire = vec![b'R', 1];
            wire.extend([1; 48]);
            wire.extend(position.request("main", mode));
            assert_eq!(request.encode(), wire);
            assert_eq!(AttachRequest::decode(&wire).unwrap(), request);
            for len in 0..=wire.len() - 4 {
                AttachRequest::decode(&wire[..len]).unwrap_err();
            }
            wire.drain(1..50);
            wire.insert(1, 0);
            AttachRequest::decode(&wire).unwrap_err();
        }
    }

    #[test]
    fn reject_truncated_zero_and_unsafe_requests() {
        let block = Address::decode(&[1; 48]).unwrap();
        let bound = Address::Bound(block);
        Address::decode(&[0; 48]).unwrap_err();
        for wire in [
            &[BOUND, 0][..],
            &[RESUME, 0],
            &[WATCH, 0, 0xff],
            &[WATCH, 2],
        ] {
            AttachRequest::decode(wire).unwrap_err();
        }
        let mut replacement = block;
        replacement.process = Address::decode(&[2; 48]).unwrap().process;
        bound.check(replacement).unwrap_err();
        let wire = AttachRequest::Open {
            address: bound,
            name: "main",
            mode: AttachMode::Watch,
        }
        .encode();
        for len in 0..50 {
            AttachRequest::decode(&wire[..len]).unwrap_err();
        }
        assert_eq!(AttachRequest::decode(&wire).unwrap().address(), bound);
    }

    #[test]
    fn reject_zero_or_overflowing_cell_extents() {
        for width in [0_u16, u16::MAX] {
            let mut bytes = [1; 8];
            bytes[..4].copy_from_slice(&[0, 24, 0, 80]);
            bytes[4..6].copy_from_slice(&width.to_be_bytes());
            assert!(GridSize::decode(&bytes).is_none());
        }
    }
}
