use anyhow::Result;
use kade_release::Digest;
use std::fmt::{self, Display, Formatter};
#[cfg(target_os = "linux")]
use std::str::FromStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SignedInstall {
    Fresh,
    Unrecorded(Digest),
    Recorded {
        executable: Digest,
        evidence: Digest,
    },
}

impl SignedInstall {
    pub(super) fn inspected(executable: Digest, evidence: &[u8]) -> Result<Self> {
        if evidence.is_empty() {
            return Ok(Self::Unrecorded(executable));
        }
        Ok(Self::Recorded {
            executable,
            evidence: Digest::read(evidence)?,
        })
    }
}

impl Display for SignedInstall {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fresh => f.write_str("fresh"),
            Self::Unrecorded(executable) => write!(f, "{executable}"),
            Self::Recorded {
                executable,
                evidence,
            } => write!(f, "{executable}:{evidence}"),
        }
    }
}

#[cfg(target_os = "linux")]
impl FromStr for SignedInstall {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        if value == "fresh" {
            return Ok(Self::Fresh);
        }
        if let Some((executable, evidence)) = value.split_once(':') {
            return Ok(Self::Recorded {
                executable: executable.parse()?,
                evidence: evidence.parse()?,
            });
        }
        Ok(Self::Unrecorded(value.parse()?))
    }
}
