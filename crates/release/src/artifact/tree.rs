use crate::feed::MAX_ARTIFACT;
use crate::{Architecture, Digest, Target};
use anyhow::{Context as _, Result, ensure};
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest as _, Sha256};
use std::fs::{self, File};
use std::io::{self, Read as _, Seek as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

const MAX_FILES: usize = 16_384;
const MAX_TREE: u64 = 1024 * 1024 * 1024;

fn tree_digest(root: &Path) -> Result<Digest> {
    let mut hash = Sha256::new();
    walk(root, |path, mode, file| {
        let name = path.as_os_str().as_encoded_bytes();
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name);
        hash.update(mode.to_le_bytes());
        if let Some(file) = file {
            hash.update(Digest::read(file)?.bytes());
        }
        Ok(())
    })?;
    Ok(Digest::from_hash(hash))
}

pub(crate) fn pack(target: Target, source: &Path, mut output: &File) -> Result<Option<Digest>> {
    if let Target::LinuxHost(cpu) = target {
        ensure!(
            source.symlink_metadata()?.is_file(),
            "Use a regular Linux host executable"
        );
        let mut file = File::open(source)?;
        ensure!(
            Architecture::linux_elf(&mut file)? == cpu,
            "The Linux host artifact has the wrong CPU architecture"
        );
        file.rewind()?;
        io::copy(&mut file.take(MAX_ARTIFACT + 1), &mut output)?;
        return Ok(None);
    }

    validate_pair(target, source)?;
    let mut archive = tar::Builder::new(GzEncoder::new(output, Compression::fast()));
    walk(source, |path, mode, file| {
        let mut header = tar::Header::new_gnu();
        header.set_mode(mode);
        if let Some(file) = file {
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(file.metadata()?.len());
            archive.append_data(&mut header, path, file)?;
        } else {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            archive.append_data(&mut header, path, io::empty())?;
        }
        Ok(())
    })?;
    archive.into_inner()?.finish()?;
    Ok(Some(tree_digest(source)?))
}

fn validate_pair(target: Target, path: &Path) -> Result<()> {
    let (cpu, members) = match target {
        Target::MacDesktop(cpu) => (
            cpu,
            [
                "Kade.app/Contents/MacOS/Kade",
                "Kade.app/Contents/Helpers/kade",
            ],
        ),
        Target::LinuxDesktop(cpu) => (cpu, ["bin/kade-desktop", "bin/kade"]),
        Target::LinuxHost(_) => anyhow::bail!("Use a paired desktop release"),
    };
    for member in members {
        let path = path.join(member);
        let metadata = path.symlink_metadata()?;
        ensure!(
            metadata.is_file() && metadata.permissions().mode() & 0o111 == 0o111,
            "Expected an executable Kade pair at {}",
            path.display()
        );
        let file = File::open(&path)?;
        let actual = if matches!(target, Target::MacDesktop(_)) {
            mac_cpu(file)
        } else {
            Architecture::linux_elf(file)
        };
        ensure!(
            actual.with_context(|| format!("Read the executable at {}", path.display()))? == cpu,
            "The desktop pair has the wrong CPU architecture"
        );
    }
    Ok(())
}

fn mac_cpu(mut file: File) -> Result<Architecture> {
    let mut header = [0; 32];
    file.read_exact(&mut header)?;
    ensure!(
        &header[..4] == b"\xcf\xfa\xed\xfe" && header[12..16] == 2u32.to_le_bytes(),
        "Expected a thin 64-bit macOS Mach-O executable"
    );
    let cpu = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    match cpu {
        0x0100_0007 => Ok(Architecture::X86_64),
        0x0100_000c => Ok(Architecture::Aarch64),
        _ => anyhow::bail!("Unsupported macOS CPU architecture"),
    }
}

fn walk(root: &Path, mut visit: impl FnMut(&Path, u32, Option<File>) -> Result<()>) -> Result<()> {
    ensure!(
        root.symlink_metadata()?.is_dir(),
        "Expected a desktop package directory"
    );
    let mut pending = vec![root.to_owned()];
    let mut files = 0;
    let mut bytes = 0;
    while let Some(directory) = pending.pop() {
        let mut entries = directory
            .read_dir()?
            .take(MAX_FILES + 1)
            .collect::<io::Result<Vec<_>>>()?;
        entries.sort_unstable_by_key(fs::DirEntry::file_name);
        for entry in entries {
            files += 1;
            ensure!(
                files <= MAX_FILES,
                "The desktop package contains too many files"
            );
            let path = entry.path();
            let name = path.strip_prefix(root)?;
            let meta = path.symlink_metadata()?;
            let mode = meta.permissions().mode() & 0o7777;
            if meta.is_dir() {
                ensure!(
                    mode & 0o7022 == 0 && mode & 0o700 == 0o700,
                    "Invalid desktop directory permissions"
                );
                visit(name, 0o755, None)?;
                pending.push(path);
            } else {
                ensure!(
                    meta.is_file() && matches!(mode, 0o644 | 0o755),
                    "Invalid desktop file or permissions at {}",
                    path.display()
                );
                bytes += meta.len().min(MAX_TREE + 1);
                ensure!(bytes <= MAX_TREE, "The desktop package is too large");
                visit(name, mode, Some(File::open(&path)?))?;
            }
        }
    }
    Ok(())
}
