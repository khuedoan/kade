//! Persistent resource keys and the lifetime of a single running process.
use serde::{Deserialize, Serialize};
use std::fmt;
use std::num::NonZeroU128;
use std::str::FromStr;

macro_rules! identity {
    ($name:ident, $description:literal) => {
        #[doc = $description]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[cfg_attr(feature = "schema", schemars(schema_with = "hex::schema"))]
        #[derive(
            Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
        )]
        pub struct $name(#[serde(with = "hex")] pub NonZeroU128);

        impl FromStr for $name {
            type Err = &'static str;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                parse_id(text).map(Self)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "{:032x}", self.0)
            }
        }
    };
}

identity!(
    BootId,
    "One run of a host. An endpoint can serve many successive boots."
);
identity!(ProcessId, "One terminal process within a boot.");
identity!(
    BlockId,
    "A resource identity independent of placement or a running process."
);
identity!(
    SessionId,
    "Stable catalog key. A session rename changes only the display name."
);
identity!(
    RequestId,
    "One client attempt, independent of the resources it creates."
);

identity!(WindowId, "One tab across moves, reconnects and Undo.");
identity!(
    ClientId,
    "One workspace client across streams and reconnects."
);
identity!(RegistrationId, "One registered desktop control stream.");
identity!(CloseId, "One pane or tab selection held for Undo.");

impl RequestId {
    /// Use the nonzero bytes of one client-generated request key.
    #[must_use]
    pub const fn new(bytes: [u8; 16]) -> Option<Self> {
        match NonZeroU128::new(u128::from_be_bytes(bytes)) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }
}

/// The name and immutable identity of one terminal process.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalBinding {
    /// Name for display or a new lookup.
    pub name: String,
    /// Exact target for subsequent input, output and waits.
    pub process: ProcessRef,
}

/// A wire address survives layout changes but expires on process replacement.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessRef {
    /// Host run confirmed by the catalog.
    pub boot: BootId,
    /// Persistent terminal selected by the viewer.
    pub block: BlockId,
    /// Process initially attached by the viewer.
    pub process: ProcessId,
}

impl fmt::Display for ProcessRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}{}{}", self.boot, self.block, self.process)
    }
}

/// Required wire format for every workspace identity.
pub const ID_INPUT_ERROR: &str = "Use a nonzero ID of 32 lowercase hexadecimal digits";

fn parse_id(text: &str) -> Result<NonZeroU128, &'static str> {
    if text.len() != 32 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err("Expected 32 lowercase hex digits");
    }
    NonZeroU128::from_str_radix(text, 16).map_err(|_| "Zero ID")
}

mod hex {
    use super::{NonZeroU128, parse_id};
    use serde::de::Error as _;
    use serde::{Deserialize as _, Deserializer, Serializer};

    #[cfg(feature = "schema")]
    pub(super) fn schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^[0-9a-f]{32}$",
            "not": { "const": "00000000000000000000000000000000" }
        })
    }

    pub(super) fn serialize<S: Serializer>(
        id: &NonZeroU128,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("{id:032x}"))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<NonZeroU128, D::Error> {
        let text = String::deserialize(deserializer)
            .map_err(|_| D::Error::custom(super::ID_INPUT_ERROR))?;
        parse_id(&text).map_err(|_| D::Error::custom(super::ID_INPUT_ERROR))
    }
}

#[cfg(test)]
mod tests {
    use super::{NonZeroU128, SessionId};
    #[test]
    fn session_keys_are_canonical_and_nonzero() {
        let id = SessionId(NonZeroU128::MIN);
        assert_eq!(id.to_string().parse(), Ok(id));
        for invalid in [
            "work",
            "1",
            &"0".repeat(32),
            &"F".repeat(32),
            &format!("+{}", "1".repeat(31)),
        ] {
            invalid.parse::<SessionId>().unwrap_err();
        }
    }
}
