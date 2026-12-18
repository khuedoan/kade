use super::super::report::{LocalError, Output};
use super::super::signed::SignedInstall;
use super::diagnostic::{self, RemoteOperation};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_release::{Architecture, Digest, Offer};
use std::fs::File;
use std::io::{self, Seek as _, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Copy)]
pub(super) enum UploadPolicy<'a> {
    Create,
    Replace(Digest),
    Signed {
        expected: SignedInstall,
        offer: &'a Offer,
    },
}

pub(super) struct Binary {
    file: File,
    bytes: u64,
    architecture: Architecture,
    pub(super) fingerprint: Digest,
}

impl Binary {
    pub(super) fn open(path: &Path) -> Result<Self> {
        Self::read(
            File::open(path)
                .with_context(|| format!("Cannot read Kade executable {}", path.display()))?,
        )
    }

    pub(super) fn read(mut file: File) -> Result<Self> {
        let metadata = file.metadata()?;
        ensure!(
            metadata.is_file(),
            "The Kade executable must be a regular file"
        );
        let bytes = metadata.len();
        let architecture =
            Architecture::linux_elf(&mut file).context(LocalError::InvalidExecutable)?;
        file.rewind()?;
        let fingerprint = Digest::read(&mut file)?;
        file.rewind()?;
        Ok(Self {
            file,
            bytes,
            architecture,
            fingerprint,
        })
    }

    pub(super) const fn architecture(&self) -> Architecture {
        self.architecture
    }

    pub(super) fn send(
        mut self,
        mut command: Command,
        output: Output,
        policy: UploadPolicy<'_>,
    ) -> Result<()> {
        diagnostic::run(
            command.stdin(Stdio::piped()),
            output,
            RemoteOperation::Upload,
            |child| {
                let mut input = child.stdin.take().context("Missing SSH input pipe")?;
                let architecture = self.architecture.machine();
                let (expected, version, evidence) = match policy {
                    UploadPolicy::Create => (
                        "-".to_owned(),
                        env!("CARGO_PKG_VERSION").to_owned(),
                        &[][..],
                    ),
                    UploadPolicy::Replace(previous) => (
                        previous.to_string(),
                        env!("CARGO_PKG_VERSION").to_owned(),
                        &[][..],
                    ),
                    UploadPolicy::Signed { expected, offer } => (
                        expected.to_string(),
                        offer.version().to_string(),
                        offer.evidence(),
                    ),
                };
                writeln!(
                    input,
                    "{architecture} {} {WORKSPACE_PROTOCOL} {version} {} {expected} {}",
                    self.bytes,
                    self.fingerprint,
                    evidence.len(),
                )
                .and_then(|()| input.write_all(evidence))
                .and_then(|()| io::copy(&mut self.file, &mut input))
                .context("Cannot send the Kade executable over SSH")?;
                Ok(())
            },
        )
    }
}
