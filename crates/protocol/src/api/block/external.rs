//! Names and field types for a host-installed executable provider.

use serde::de::{Error as _, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;
use std::str::FromStr;

/// An ASCII identifier for an installed provider or its method.
#[cfg_attr(
    feature = "schema",
    derive(schemars::JsonSchema),
    schemars(schema_with = "name_schema")
)]
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(try_from = "String")]
pub struct ExternalName(String);

#[cfg(feature = "schema")]
fn name_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "type": "string", "pattern": "^[a-z][a-z0-9-]{0,47}$" })
}

impl ExternalName {
    /// Get the validated identifier.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ExternalName {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        if name.len() <= 48
            && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            Ok(Self(name))
        } else {
            Err("Expected 1 to 48 lowercase letters, digits or hyphens, starting with a letter")
        }
    }
}

impl FromStr for ExternalName {
    type Err = &'static str;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::try_from(name.to_owned())
    }
}

/// The supported value types in executable method arguments and results.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalType {
    /// A JSON boolean.
    Boolean,
    /// A signed 64-bit JSON integer.
    Integer,
    /// A JSON string.
    String,
}

/// A value in an executable method argument or result.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ExternalValue {
    /// A JSON boolean.
    Boolean(bool),
    /// A signed 64-bit JSON integer.
    Integer(i64),
    /// A JSON string.
    String(String),
}

impl ExternalValue {
    /// Get the type used in the provider manifest.
    #[must_use]
    pub const fn field_type(&self) -> ExternalType {
        match self {
            Self::Boolean(_) => ExternalType::Boolean,
            Self::Integer(_) => ExternalType::Integer,
            Self::String(_) => ExternalType::String,
        }
    }
}

/// An object with unique external names.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct ExternalMap<V>(BTreeMap<ExternalName, V>);

impl<V> Deref for ExternalMap<V> {
    type Target = BTreeMap<ExternalName, V>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for ExternalMap<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Unique<V>(PhantomData<V>);

        impl<'de, V: Deserialize<'de>> Visitor<'de> for Unique<V> {
            type Value = ExternalMap<V>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object with unique provider field names")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = BTreeMap::new();
                while let Some((key, value)) = map.next_entry()? {
                    if entries.insert(key, value).is_some() {
                        return Err(A::Error::custom("duplicate provider field name"));
                    }
                }
                Ok(ExternalMap(entries))
            }
        }

        deserializer.deserialize_map(Unique(PhantomData))
    }
}

/// An object of named scalar values.
pub type ExternalFields = ExternalMap<ExternalValue>;

/// The exact argument and result fields for an executable method.
#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalMethod {
    /// Required argument fields.
    pub args: ExternalMap<ExternalType>,
    /// Required result fields.
    pub result: ExternalMap<ExternalType>,
}

/// Methods keyed by their installed names.
pub type ExternalMethods = ExternalMap<ExternalMethod>;

/// Custom event fields keyed by the declared event name.
pub type ExternalEventSchemas = ExternalMap<ExternalMap<ExternalType>>;
