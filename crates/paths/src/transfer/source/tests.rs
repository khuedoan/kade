use super::super::{LinkPolicy, MetadataPolicy};
use super::{ArchivePolicy, Source, SourceLimits, open_checked};
use anyhow::Result;
use std::fs;
use std::io::{Read as _, Write as _};
use std::os::unix::fs::symlink;
use std::path::Path;
use tempfile::tempdir;

#[test]
fn a_preview_sees_growth_but_a_copy_stops_at_the_admitted_length() -> Result<()> {
    let root = tempdir()?;
    let path = root.path().canonicalize()?.join("log");
    let limits = SourceLimits {
        file: 3,
        tree: 1024,
    };
    for (policy, expected) in [
        (ArchivePolicy::Plain, &b"abcd"[..]),
        (ArchivePolicy::Private, b"abc"),
        (
            ArchivePolicy::Copy(MetadataPolicy::PrivateMode, LinkPolicy::Internal),
            b"abc",
        ),
    ] {
        fs::write(&path, b"abc")?;
        let source = open_checked(&path, false, limits, policy, || false)?;
        assert_eq!(source.size(), 3);
        let Source::File(file) = source else {
            panic!("expected a file")
        };
        fs::OpenOptions::new()
            .append(true)
            .open(&path)?
            .write_all(b"def")?;
        let (input, limit) = file.into_reader();
        let mut data = Vec::new();
        input.take(limit).read_to_end(&mut data)?;
        assert_eq!(data, expected);
    }
    Ok(())
}

fn measure(path: &Path) -> Result<Source> {
    let limits = SourceLimits {
        file: 4096,
        tree: 4096,
    };
    let policy = ArchivePolicy::Copy(MetadataPolicy::PrivateMode, LinkPolicy::Internal);
    Ok(open_checked(
        &path.canonicalize()?,
        true,
        limits,
        policy,
        || false,
    )?)
}

#[test]
fn a_live_log_contributes_only_its_measured_prefix() -> Result<()> {
    let root = tempdir()?;
    let file = root.path().join("build.log");
    let prefix = vec![42; 513];
    fs::write(&file, &prefix)?;
    let source = measure(root.path())?;
    let expected = source.size();
    fs::OpenOptions::new()
        .append(true)
        .open(file)?
        .write_all(&[5; 4096])?;
    let bytes = source.archive_bytes()?;
    assert_eq!(bytes.len() as u64, expected);
    let mut archive = tar::Archive::new(&bytes[..]);
    let mut entries = archive.entries()?;
    let mut log = entries.next().expect("missing build.log")?;
    assert_eq!(log.path()?.as_ref(), Path::new("build.log"));
    let mut contents = Vec::new();
    log.read_to_end(&mut contents)?;
    assert_eq!(contents, prefix);
    assert!(entries.next().is_none());
    Ok(())
}

#[test]
fn a_new_file_at_the_measured_name_requires_a_fresh_copy() -> Result<()> {
    let root = tempdir()?;
    let child = root.path().join("project");
    fs::create_dir(&child)?;
    let path = child.join("report");
    for updated in [&b"after"[..], b"after an editor save"] {
        fs::write(&path, b"first")?;
        let source = measure(root.path())?;
        let replacement = child.join("replacement");
        fs::write(&replacement, updated)?;
        fs::rename(&replacement, &path)?;
        let error = source.archive_bytes().unwrap_err();
        assert!(error.to_string().contains("project/report"), "{error}");
        let bytes = measure(root.path())?.archive_bytes()?;
        let mut archive = tar::Archive::new(&bytes[..]);
        let mut report = archive.entries()?.nth(1).expect("missing report")?;
        assert_eq!(report.path()?.as_ref(), Path::new("project/report"));
        let mut contents = Vec::new();
        report.read_to_end(&mut contents)?;
        assert_eq!(contents, updated);
    }
    Ok(())
}

#[test]
fn the_folder_list_is_fixed_before_sending() -> Result<()> {
    let root = tempdir()?;
    let child = root.path().join("build");
    fs::create_dir(&child)?;
    fs::write(child.join("old"), b"old")?;
    let source = measure(root.path())?;
    let expected = source.size();
    fs::write(child.join("new"), b"new")?;
    symlink("/outside", root.path().join("late"))?;
    let bytes = source.archive_bytes()?;
    assert_eq!(bytes.len() as u64, expected);
    let names = tar::Archive::new(&bytes[..])
        .entries()?
        .map(|member| Ok(member?.path()?.into_owned()))
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(names, [Path::new("build"), Path::new("build/old")]);
    Ok(())
}

#[test]
fn missing_or_shorter_members_fail_even_if_another_file_fills_the_gap() -> Result<()> {
    let root = tempdir()?;
    let child = root.path().join("build");
    fs::create_dir(&child)?;
    let file = child.join("log");
    fs::write(&file, b"three")?;
    let shorter = measure(root.path())?;
    fs::write(&file, b"two")?;
    let error = shorter.archive_bytes().unwrap_err();
    assert!(error.to_string().contains("build/log"), "{error}");

    let missing = measure(root.path())?;
    fs::rename(&file, child.join("alt"))?;
    let error = missing.archive_bytes().unwrap_err();
    assert!(error.to_string().contains("build/log"), "{error}");
    Ok(())
}

#[test]
fn a_replaced_parent_never_redirects_a_planned_read() -> Result<()> {
    let root = tempdir()?;
    let outside = tempdir()?;
    let child = root.path().join("build");
    fs::create_dir(&child)?;
    fs::write(child.join("log"), b"first")?;
    fs::write(outside.path().join("log"), b"other")?;
    let source = measure(root.path())?;
    fs::remove_file(child.join("log"))?;
    fs::remove_dir(&child)?;
    symlink(outside.path(), child)?;
    let error = source.archive_bytes().unwrap_err();
    assert!(error.to_string().contains("build"), "{error}");
    Ok(())
}
