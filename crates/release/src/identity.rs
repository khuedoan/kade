use anyhow::{Result, bail};
use data_encoding::HEXLOWER;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest as _, Sha256};
use std::env::consts::{ARCH, OS};
use std::fmt::{self, Display, Formatter};
use std::io::{self, Read};
use std::num::{NonZeroU64, ParseIntError};
use std::str::FromStr;

/// A release channel.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    /// The stable channel.
    #[default]
    Stable,
    /// The preview channel.
    Preview,
    /// The snapshot channel.
    Snapshot,
}

impl Channel {
    /// The channels in the order shown to the user.
    pub const ALL: [Self; 3] = [Self::Stable, Self::Preview, Self::Snapshot];

    /// The channel name in paths and commands.
    #[must_use]
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Preview => "preview",
            Self::Snapshot => "snapshot",
        }
    }

    /// The channel name for display.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Preview => "Preview",
            Self::Snapshot => "Snapshot",
        }
    }
}

impl FromStr for Channel {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "stable" => Ok(Self::Stable),
            "preview" => Ok(Self::Preview),
            "snapshot" => Ok(Self::Snapshot),
            _ => bail!("Use stable, preview, or snapshot for the release channel"),
        }
    }
}

/// A supported 64-bit CPU architecture.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Architecture {
    /// 64-bit x86.
    X86_64,
    /// 64-bit ARM.
    Aarch64,
}

impl Architecture {
    /// Read the architecture of a 64-bit Linux ELF executable.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid ELF header or unsupported architecture.
    pub fn linux_elf(mut file: impl Read) -> Result<Self> {
        use anyhow::{Context as _, ensure};
        let mut header = [0; 64];
        file.read_exact(&mut header)
            .context("Expected a 64-bit Linux ELF executable")?;
        ensure!(
            header.starts_with(b"\x7fELF\x02\x01\x01")
                && matches!(header[7], 0 | 3)
                && matches!(u16::from_le_bytes([header[16], header[17]]), 2 | 3),
            "Expected a 64-bit Linux ELF executable"
        );
        match u16::from_le_bytes([header[18], header[19]]) {
            62 => Ok(Self::X86_64),
            183 => Ok(Self::Aarch64),
            _ => bail!("The Linux executable must use x86-64 or ARM64"),
        }
    }

    /// The machine name reported by Linux.
    #[must_use]
    pub const fn machine(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
        }
    }
}

impl FromStr for Architecture {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "x86_64" => Ok(Self::X86_64),
            "aarch64" => Ok(Self::Aarch64),
            _ => bail!("No prebuilt release supports CPU architecture {value:?}"),
        }
    }
}

/// An artifact for one operating system, architecture, and purpose.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(try_from = "String", into = "String")]
pub enum Target {
    /// A macOS application and its bundled CLI.
    MacDesktop(Architecture),
    /// A Linux application and its sibling CLI.
    LinuxDesktop(Architecture),
    /// A Linux host and CLI executable.
    LinuxHost(Architecture),
}

impl Target {
    /// The desktop artifact for the current build.
    ///
    /// # Errors
    ///
    /// Returns an error on unsupported systems.
    pub fn desktop() -> Result<Self> {
        let cpu = ARCH.parse()?;
        match OS {
            "macos" => Ok(Self::MacDesktop(cpu)),
            "linux" => Ok(Self::LinuxDesktop(cpu)),
            _ => bail!("This system does not support signed desktop updates"),
        }
    }

    pub(super) const fn is_desktop(self) -> bool {
        !matches!(self, Self::LinuxHost(_))
    }

    const fn system(self) -> &'static str {
        match self {
            Self::MacDesktop(_) => "macos-desktop",
            Self::LinuxDesktop(_) => "linux-desktop",
            Self::LinuxHost(_) => "linux-host",
        }
    }
}

impl Display for Target {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        let (Self::MacDesktop(cpu) | Self::LinuxDesktop(cpu) | Self::LinuxHost(cpu)) = *self;
        write!(formatter, "{}-{}", self.system(), cpu.machine())
    }
}

impl From<Target> for String {
    fn from(target: Target) -> Self {
        target.to_string()
    }
}

impl TryFrom<String> for Target {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        value.parse()
    }
}

impl FromStr for Target {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        let (kind, cpu) = value.rsplit_once('-').unwrap_or_default();
        match kind {
            "macos-desktop" => Ok(Self::MacDesktop(cpu.parse()?)),
            "linux-desktop" => Ok(Self::LinuxDesktop(cpu.parse()?)),
            "linux-host" => Ok(Self::LinuxHost(cpu.parse()?)),
            _ => bail!("Unknown Kade release target {value:?}"),
        }
    }
}

/// The distributor's monotonically increasing release number.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(transparent)]
pub struct Sequence(NonZeroU64);

impl Display for Sequence {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        Display::fmt(&self.0, formatter)
    }
}

impl FromStr for Sequence {
    type Err = ParseIntError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value.parse().map(Self)
    }
}

/// A SHA-256 digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Digest([u8; 32]);

impl Digest {
    /// Read and hash a stream.
    ///
    /// # Errors
    ///
    /// Returns read errors.
    pub fn read(mut input: impl Read) -> io::Result<Self> {
        let mut hash = Sha256::new();
        let mut buffer = [0; 8192];
        loop {
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
        Ok(Self::from_hash(hash))
    }

    pub(super) fn from_hash(hash: Sha256) -> Self {
        Self(hash.finalize().into())
    }

    pub(super) const fn bytes(self) -> [u8; 32] {
        self.0
    }
}

impl Display for Digest {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str(&HEXLOWER.encode(&self.0))
    }
}

impl FromStr for Digest {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        decode_hex(value).map(Self)
    }
}

impl Serialize for Digest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

pub(super) fn decode_hex<const N: usize>(value: &str) -> Result<[u8; N]> {
    let bytes = HEXLOWER.decode(value.as_bytes())?;
    bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("Expected {N} bytes in hexadecimal"))
}
