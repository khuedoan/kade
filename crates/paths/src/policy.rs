//! Machine policy comes only from administrator-controlled locations.

use std::io;
use std::path::Path;

const LIMIT: usize = 16 * 1024;

/// The system directory is independent of the user's environment and Kade settings.
#[cfg(target_vendor = "apple")]
pub const DIRECTORY: &str = "/Library/Application Support/Kade";
/// System configuration directory.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub const DIRECTORY: &str = "/etc/kade";

fn read_file(dir: &Path) -> io::Result<String> {
    use rustix::fs::{Mode, OFlags, open, openat};
    use std::fs::File;
    use std::io::Read as _;
    use std::os::unix::fs::MetadataExt as _;

    let trusted = |file: &File| -> io::Result<()> {
        let info = file.metadata()?;
        if info.uid() != 0 || info.mode() & 0o022 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Only root may own or write the Kade policy and its directory",
            ));
        }
        Ok(())
    };

    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let directory = File::from(open(dir, flags | OFlags::DIRECTORY, Mode::empty())?);
    trusted(&directory)?;
    let file = File::from(openat(
        &directory,
        "device-policy.json",
        flags | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    trusted(&file)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a Kade policy file",
        ));
    }
    let mut text = String::new();
    file.take(LIMIT as u64 + 1).read_to_string(&mut text)?;
    Ok(text)
}

#[cfg(target_os = "macos")]
fn profile() -> io::Result<Option<String>> {
    use objc2::AnyThread as _;
    use objc2_foundation::{NSString, NSUserDefaults};

    let domain = NSString::from_str("dev.kade");
    let key = NSString::from_str("KadeDevicePolicy");
    let settings = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&domain))
        .ok_or_else(|| io::Error::other("Cannot read managed Kade preferences"))?;
    if !settings.objectIsForcedForKey_inDomain(&key, &domain) {
        return Ok(None);
    }
    let text = settings
        .objectForKey(&key)
        .and_then(|value| value.downcast::<NSString>().ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "KadeDevicePolicy must be a string",
            )
        })?;
    Ok(Some(text.to_string()))
}

fn optional(value: io::Result<String>) -> io::Result<Option<String>> {
    match value {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

/// Read the system file and any forced platform settings. Missing sources impose no rules.
///
/// # Errors
/// A present source must be trusted, readable, UTF-8 and at most 16 KiB.
pub fn sources() -> io::Result<Vec<String>> {
    let entries = [
        optional(read_file(Path::new(DIRECTORY)))?,
        #[cfg(target_os = "macos")]
        profile()?,
    ];
    let sources: Vec<_> = entries.into_iter().flatten().collect();
    if sources.iter().any(|s| s.len() > LIMIT) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Kade policy exceeds 16 KiB",
        ));
    }
    Ok(sources)
}

#[cfg(test)]
mod tests {
    use super::{optional, read_file};
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    #[test]
    fn a_missing_policy_differs_from_one_the_user_can_change() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("kade");
        assert!(optional(read_file(&dir)).unwrap().is_none());
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("device-policy.json"), "{}").unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).unwrap();
        optional(read_file(&dir)).unwrap_err();
        let link = temp.path().join("link");
        symlink(&dir, &link).unwrap();
        optional(read_file(&link)).unwrap_err();
    }
}
