use super::super::report::{LocalError, Output, Progress, Stage};
use super::super::signed::SignedInstall;
use super::diagnostic::{self, RemoteOperation};
use super::{Binary, Confirmation, Destination, REMOTE, Reason, Startup, UploadPolicy};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use kade_release::{Architecture, Channel, Digest, Feed, Offer, Target};
use std::io::{self, Read};
use std::process::Stdio;
use std::str;

impl Destination {
    pub(super) fn apply_channel(
        &self,
        channel: Channel,
        startup: Startup,
        confirmation: Confirmation,
        progress: &mut Progress,
    ) -> Result<()> {
        let (feed, probe) = progress.step(Stage::InspectRelease, |output| {
            let feed = Feed::packaged()
                .context(LocalError::InvalidFeed)?
                .context(LocalError::MissingFeed)?;
            self.confirm(
                confirmation,
                output,
                "Read the Linux host CPU architecture and installed release",
                "",
            )?;
            Ok((feed, self.inspect_upload(output)?))
        })?;
        let (binary, offer, expected) = progress.step(Stage::VerifyRelease, |output| {
            let mut fields = probe.splitn(3, |byte| *byte == b'\n');
            let cpu: Architecture =
                str::from_utf8(fields.next().context(Reason::InvalidInspection)?)
                    .context(Reason::InvalidInspection)?
                    .parse()
                    .context(Reason::WrongArchitecture)?;
            let target = Target::LinuxHost(cpu);
            let installed = str::from_utf8(fields.next().context(Reason::InvalidInspection)?)
                .context(Reason::InvalidInspection)?;
            let evidence = fields.next().context(Reason::InvalidInspection)?;
            ensure!(
                evidence.len() as u64 <= Feed::MAX_RECORD_BYTES,
                Reason::InvalidInspection
            );

            let offer = feed
                .check(channel, target)?
                .with_context(|| format!("No {} release for {target}", channel.label()))?;
            ensure!(
                offer.protocol() == WORKSPACE_PROTOCOL,
                "The release uses a different workspace protocol. Use a compatible Kade client."
            );
            let (expected, previous) = inspect_release(&feed, target, &offer, installed, evidence)?;
            let mut review = format!("\n{}", offer.review());
            if let Some(previous) = &previous {
                use std::fmt::Write as _;
                write!(review, "\nInstalled release\n{}", previous.review())?;
            }
            self.confirm(
                confirmation,
                output,
                "Upload and verify the signed release at ~/.kade-ssh/kade",
                &review,
            )?;

            let binary = Binary::read(feed.download(&offer)?.into_host()?)?;
            ensure!(
                binary.architecture() == cpu && binary.fingerprint == offer.digest(),
                "The signed executable does not match the SSH host target"
            );
            Ok((binary, offer, expected))
        })?;
        progress.step(Stage::InstallStartup, |output| {
            self.confirm(
                confirmation,
                output,
                &format!(
                    "Install the verified release and start the Kade user service. Replacement requires a stopped service and workspace. {}",
                    startup.linger_description()
                ),
                "",
            )?;
            let script = include_str!("upload.sh");
            binary.send(
                self.command(&format!("{REMOTE}set --{}\n{script}", startup.ssh_arg()), output),
                output,
                UploadPolicy::Signed {
                    expected,
                    offer: &offer,
                },
            )
        })
    }

    fn inspect_upload(&self, output: Output) -> Result<Vec<u8>> {
        let script = include_str!("inspect.sh");
        let limit = Feed::MAX_RECORD_BYTES + 1;
        let mut command = self.command(&format!("{REMOTE}set -- {limit}\n{script}"), output);
        diagnostic::run(
            command.stdin(Stdio::null()).stdout(Stdio::piped()),
            output,
            RemoteOperation::Inspect,
            |child| {
                let stdout = child.stdout.take().context("Missing SSH output pipe")?;
                read_inspection(stdout)
            },
        )
    }
}

fn read_inspection(mut stdout: impl Read) -> Result<Vec<u8>> {
    const MACHINE_LINE: u64 = Architecture::Aarch64.machine().len() as u64 + 1;
    const SHA256_LINE: u64 = 64 + 1;
    const MAX_INSPECTION: u64 = MACHINE_LINE + SHA256_LINE + Feed::MAX_RECORD_BYTES;

    let mut probe = Vec::new();
    (&mut stdout)
        .take(MAX_INSPECTION + 1)
        .read_to_end(&mut probe)?;
    io::copy(&mut stdout, &mut io::sink())?;
    ensure!(
        (probe.len() as u64) <= MAX_INSPECTION,
        Reason::InvalidInspection
    );
    Ok(probe)
}

fn inspect_release(
    feed: &Feed,
    target: Target,
    offer: &Offer,
    installed: &str,
    evidence: &[u8],
) -> Result<(SignedInstall, Option<Offer>)> {
    if installed == "-" {
        ensure!(evidence.is_empty(), Reason::InvalidInspection);
        return Ok((SignedInstall::Fresh, None));
    }

    let executable: Digest = installed.parse().context(Reason::InvalidInspection)?;
    let expected = SignedInstall::inspected(executable, evidence)?;
    let changed = executable != offer.digest();
    if evidence.is_empty() {
        ensure!(
            !changed,
            "The installed executable has no signed release record. Use the matching signed release or --replace-binary with the previous trusted build."
        );
        return Ok((expected, None));
    }

    let previous = feed
        .verify(target, evidence)
        .context(Reason::ReleaseRecordInvalid)?;
    ensure!(
        executable == previous.digest(),
        Reason::ReleaseRecordInvalid
    );
    ensure!(
        offer.sequence() > previous.sequence()
            || (offer.sequence() == previous.sequence() && !changed),
        "The channel does not offer a newer release for this host"
    );
    Ok((expected, Some(previous)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspection_accepts_a_full_record_and_checks_for_trailing_data() -> Result<()> {
        let mut probe = format!("aarch64\n{}\n", "f".repeat(64)).into_bytes();
        probe.resize(probe.len() + usize::try_from(Feed::MAX_RECORD_BYTES)?, b'x');
        assert_eq!(read_inspection(probe.as_slice())?, probe);
        probe.push(b'x');
        let error = read_inspection(probe.as_slice()).unwrap_err();
        assert!(error.is::<Reason>());
        Ok(())
    }
}
