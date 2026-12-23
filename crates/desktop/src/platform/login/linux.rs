use super::{Preference, Registration, Status};
use anyhow::{Context as _, Result, bail, ensure};
#[cfg(target_os = "linux")]
use std::env;
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

const ENTRY: &str = "dev.kade.desktop-launch-at-login.desktop";
const MAX_ENTRY: u64 = 8192;

#[cfg(target_os = "linux")]
pub(super) fn desktop() -> Result<impl Registration> {
    let config = match env::var_os("XDG_CONFIG_HOME").map(PathBuf::from) {
        Some(path) if path.is_absolute() => path,
        _ => kade_paths::home()?.join(".config"),
    };
    let executable = env::current_exe().context("Cannot find the Kade desktop executable")?;
    let invoked = env::args_os().next().map(PathBuf::from);
    let app = launcher(executable, invoked.as_deref());
    ensure!(
        app.is_file(),
        "Cannot find the Kade desktop at {}",
        app.display()
    );
    Entry::try_new(&config, &app)
}

fn launcher(executable: PathBuf, invoked: Option<&Path>) -> PathBuf {
    let app = if executable
        .file_name()
        .is_some_and(|name| name == ".kade-desktop-wrapped")
    {
        executable.with_file_name("kade-desktop")
    } else {
        executable
    };

    invoked
        .filter(|path| verified_launcher_alias(path, &app))
        .map_or(app, Path::to_owned)
}

fn verified_launcher_alias(alias: &Path, executable: &Path) -> bool {
    alias.is_absolute()
        && alias
            .canonicalize()
            .is_ok_and(|target| target == executable)
}

struct Entry {
    folder: PathBuf,
    expected: String,
}

impl Entry {
    fn try_new(config: &Path, executable: &Path) -> Result<Self> {
        ensure!(
            config.is_absolute(),
            "Use an absolute XDG configuration directory."
        );
        let expected = desktop_entry(executable)?;
        ensure!(
            expected.len() as u64 <= MAX_ENTRY,
            "The Kade desktop path is too long for launch at login."
        );
        Ok(Self {
            folder: config.join("autostart"),
            expected,
        })
    }

    fn check_folder(&self) -> Result<bool> {
        match self.folder.symlink_metadata() {
            Ok(meta) => {
                ensure!(
                    meta.is_dir(),
                    "The autostart path must be a directory. Check {}.",
                    self.folder.display()
                );
                Ok(true)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => {
                Err(error).with_context(|| format!("Cannot inspect {}", self.folder.display()))
            }
        }
    }

    fn read(&self, path: &Path) -> Result<Status> {
        if !self.check_folder()? {
            return Ok(Status::Disabled);
        }
        let conflict = || {
            format!(
                "An existing login entry uses this name. Check {}.",
                path.display()
            )
        };
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Status::Disabled),
            Err(error) => {
                return Err(error).with_context(|| format!("Cannot inspect {}", path.display()));
            }
        };
        ensure!(meta.is_file() && meta.len() <= MAX_ENTRY, "{}", conflict());

        let Some(contents) = kade_paths::read_private(path, MAX_ENTRY).with_context(|| {
            format!(
                "Cannot verify the existing login entry at {}",
                path.display()
            )
        })?
        else {
            return Ok(Status::Disabled);
        };
        ensure!(contents == self.expected.as_bytes(), "{}", conflict());
        Ok(Status::Enabled)
    }

    fn apply(&self, preference: Preference) -> Result<Status> {
        let path = self.folder.join(ENTRY);
        match (self.read(&path)?, preference) {
            (Status::Disabled, Preference::Enabled) => {
                let mut file = tempfile::NamedTempFile::new_in(&self.folder)?;
                file.write_all(self.expected.as_bytes())
                    .context("Cannot write the Kade login entry")?;
                file.as_file()
                    .sync_all()
                    .context("Cannot save the Kade login entry")?;
                file.persist_noclobber(&path)
                    .with_context(|| format!("Cannot install {}", path.display()))?;
                Ok(Status::Enabled)
            }
            (Status::Enabled, Preference::Disabled) => {
                fs::remove_file(&path)
                    .with_context(|| format!("Cannot remove {}", path.display()))?;
                Ok(Status::Disabled)
            }
            (status, _) => Ok(status),
        }
    }
}

impl Registration for Entry {
    fn status(&self) -> Result<Status> {
        self.read(&self.folder.join(ENTRY))
    }

    fn set(&self, preference: Preference) -> Result<Status> {
        if !self.check_folder()? {
            if preference == Preference::Disabled {
                return Ok(Status::Disabled);
            }
            fs::create_dir_all(&self.folder).context("Cannot create the autostart directory")?;
            self.check_folder()?;
        }
        let lock = kade_paths::lock(&self.folder.join(".dev.kade.desktop-launch-at-login.lock"))
            .context("Cannot lock the Kade login entry. Try again.")?;
        let result = self.apply(preference);
        lock.unlock()
            .context("Cannot unlock the Kade login entry")?;
        result
    }
}

fn desktop_entry(executable: &Path) -> Result<String> {
    ensure!(
        executable.is_absolute(),
        "Use an absolute Kade desktop path."
    );
    let Some(path) = executable.to_str() else {
        bail!("The Kade desktop path must use UTF-8 for launch at login.");
    };
    ensure!(
        !path.contains(['%', '=']) && !path.chars().any(char::is_control),
        "The Kade desktop path contains characters an autostart entry cannot use."
    );

    let mut quoted = String::new();
    for ch in path.chars() {
        if ch == '\\' {
            quoted.push_str(r"\\\\");
        } else {
            if matches!(ch, '"' | '`' | '$') {
                // The desktop entry string is unescaped before Exec argument parsing.
                quoted.push_str(r"\\");
            }
            quoted.push(ch);
        }
    }
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Kade\nExec=\"{quoted}\"\nTerminal=false\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::{ENTRY, Entry, Preference, Registration as _, Status, desktop_entry, launcher};
    use anyhow::Result;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    #[test]
    fn creates_and_removes_only_the_owned_login_entry() -> Result<()> {
        let home = tempfile::tempdir()?;
        let entry = Entry::try_new(home.path(), Path::new("/opt/Kade Desktop/kade-desktop"))?;
        let folder = home.path().join("autostart");
        let path = folder.join(ENTRY);

        assert_eq!(entry.set(Preference::Disabled)?, Status::Disabled);
        assert!(!folder.exists());

        assert_eq!(entry.set(Preference::Enabled)?, Status::Enabled);
        let original = fs::read_to_string(&path)?;
        assert!(original.contains("Exec=\"/opt/Kade Desktop/kade-desktop\"\n"));
        assert_eq!(entry.set(Preference::Enabled)?, Status::Enabled);
        assert_eq!(fs::read_to_string(&path)?, original);
        assert_eq!(entry.set(Preference::Disabled)?, Status::Disabled);
        assert_eq!(entry.set(Preference::Disabled)?, Status::Disabled);
        assert!(!path.exists());

        fs::write(&path, b"foreign entry")?;
        for preference in [Preference::Enabled, Preference::Disabled] {
            let error = entry.set(preference).expect_err("preserve a foreign entry");
            assert!(
                error.to_string().contains("existing login entry"),
                "{error:#}"
            );
        }
        assert_eq!(fs::read(&path)?, b"foreign entry");
        fs::remove_file(&path)?;

        let target = home.path().join("target");
        fs::write(&target, &original)?;
        symlink(&target, &path)?;
        let error = entry
            .status()
            .expect_err("reject an entry that is a symlink");
        assert!(
            error.to_string().contains("existing login entry"),
            "{error:#}"
        );
        let error = entry
            .set(Preference::Disabled)
            .expect_err("preserve the symlink");
        assert!(
            error.to_string().contains("existing login entry"),
            "{error:#}"
        );
        assert_eq!(fs::read_link(&path)?, target);
        assert_eq!(fs::read_to_string(target)?, original);
        Ok(())
    }

    #[test]
    fn retains_only_an_absolute_alias_to_the_kade_launcher() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().canonicalize()?;
        let executable = path.join(".kade-desktop-wrapped");
        let app = path.join("kade-desktop");
        let profile = path.join("profile");
        fs::write(&app, b"wrapper")?;
        symlink(&app, &profile)?;
        assert_eq!(launcher(executable.clone(), Some(&profile)), profile);

        let other = path.join("other");
        fs::write(&other, b"foreign")?;
        assert_eq!(launcher(executable, Some(&other)), app);
        Ok(())
    }

    #[test]
    fn quotes_exec_paths_and_rejects_unrepresentable_paths() -> Result<()> {
        let entry = desktop_entry(Path::new(r#"/a b/\c\"$d"#))?;
        assert!(entry.contains(r#"Exec="/a b/\\\\c\\\\\\"\\$d""#));
        let relative =
            desktop_entry(Path::new("kade-desktop")).expect_err("reject a relative path");
        assert!(relative.to_string().contains("absolute"), "{relative:#}");
        for path in ["/bad/%f", "/bad/a=b", "/bad\npath"] {
            let error = desktop_entry(Path::new(path)).expect_err("reject reserved characters");
            assert!(error.to_string().contains("cannot use"), "{error:#}");
        }
        Ok(())
    }
}
