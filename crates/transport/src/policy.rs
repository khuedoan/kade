//! Device restrictions apply to both ends of remote connections. A policy never grants access.

use kade_paths::policy::sources;
use serde::{Deserialize, Serialize};
use std::io;

/// Remote operations subject to administrator policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Feature {
    /// Connect to a remote workspace or publish one.
    RemoteAccess,
    /// Add a device by invitation or SSH.
    Pairing,
    /// Publish or resolve a host address through public discovery.
    PublicDiscovery,
}

/// Effective policy, with all configured restrictions combined.
#[derive(Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct DevicePolicy {
    managed_by: String,
    allow_remote_access: bool,
    allow_pairing: bool,
    allow_public_discovery: bool,
}

impl Default for DevicePolicy {
    fn default() -> Self {
        Self {
            managed_by: String::new(),
            allow_remote_access: true,
            allow_pairing: true,
            allow_public_discovery: true,
        }
    }
}

impl DevicePolicy {
    /// Read effective restrictions without consulting the process environment.
    ///
    /// # Errors
    /// A failure to read or parse any source blocks remote operations.
    pub fn load() -> io::Result<Self> {
        Self::merge(sources()?)
    }

    fn merge(entries: Vec<String>) -> io::Result<Self> {
        let mut policy = Self::default();
        for json in entries {
            if !json.trim_start().starts_with('{') {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Expected a Kade device policy object",
                ));
            }
            let entry: Self = serde_json::from_str(&json).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Invalid Kade device policy at line {}, column {}",
                        e.line(),
                        e.column()
                    ),
                )
            })?;
            if entry.managed_by.len() > 128 || entry.managed_by.contains(char::is_control) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid Kade policy manager",
                ));
            }
            if !entry.managed_by.is_empty() && entry.managed_by != policy.managed_by {
                if !policy.managed_by.is_empty() {
                    policy.managed_by.push_str(", ");
                }
                policy.managed_by.push_str(&entry.managed_by);
            }
            policy.allow_remote_access &= entry.allow_remote_access;
            policy.allow_pairing &= entry.allow_pairing;
            policy.allow_public_discovery &= entry.allow_public_discovery;
        }
        policy.allow_pairing &= policy.allow_remote_access;
        policy.allow_public_discovery &= policy.allow_remote_access;
        Ok(policy)
    }

    /// Whether an operation can be offered under the current restrictions.
    #[must_use]
    pub const fn permits(&self, feature: Feature) -> bool {
        match feature {
            Feature::RemoteAccess => self.allow_remote_access,
            Feature::Pairing => self.allow_pairing,
            Feature::PublicDiscovery => self.allow_public_discovery,
        }
    }

    /// Check a managed feature independently of the caller's normal permissions.
    ///
    /// # Errors
    /// Return permission denied if an administrator disabled this feature.
    pub fn require(&self, feature: Feature) -> io::Result<()> {
        if self.permits(feature) {
            return Ok(());
        }
        let disabled = match feature {
            Feature::RemoteAccess => "remote access",
            Feature::Pairing => "device pairing",
            Feature::PublicDiscovery => "public address discovery",
        };
        let manager = if self.managed_by.is_empty() {
            "the system administrator"
        } else {
            &self.managed_by
        };
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("Kade device policy set by {manager} disables {disabled}"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{DevicePolicy, Feature};
    use std::io::ErrorKind;

    #[test]
    fn restrictive_sources_win_and_remote_denial_includes_all_features() {
        for reverse in [false, true] {
            let mut sources = vec![
                r#"{"managed_by":"One","allow_pairing":false}"#.into(),
                r#"{"managed_by":"Two","allow_pairing":true,"allow_public_discovery":false}"#
                    .into(),
            ];
            if reverse {
                sources.reverse();
            }
            let policy = DevicePolicy::merge(sources).unwrap();
            policy.require(Feature::RemoteAccess).unwrap();
            for feature in [Feature::Pairing, Feature::PublicDiscovery] {
                let error = policy.require(feature).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::PermissionDenied);
                assert!(error.to_string().contains("One") && error.to_string().contains("Two"));
            }
        }
        let local = DevicePolicy::merge(vec![r#"{"allow_remote_access":false}"#.into()]).unwrap();
        for feature in [
            Feature::RemoteAccess,
            Feature::Pairing,
            Feature::PublicDiscovery,
        ] {
            local.require(feature).unwrap_err();
            DevicePolicy::merge(Vec::new())
                .unwrap()
                .require(feature)
                .unwrap();
        }
    }

    #[test]
    fn invalid_or_ambiguous_policy_never_enables_remote_access() {
        for text in [
            "",
            "null",
            "[]",
            r#"{"allow_pairing":1}"#,
            r#"{"allow_pair":true}"#,
            r#"{"allow_pairing":false,"allow_pairing":true}"#,
            r#"{"managed_by":"x\ny"}"#,
        ] {
            DevicePolicy::merge(vec![text.into()]).expect_err(text);
        }
    }
}
