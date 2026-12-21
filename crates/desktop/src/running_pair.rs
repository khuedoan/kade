//! Resolve the desktop and CLI paths once per process.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::{env, io};

pub(crate) struct RunningPair {
    desktop: PathBuf,
    cli: PathBuf,
}

impl RunningPair {
    pub(crate) fn current() -> io::Result<&'static Self> {
        static RUNNING: LazyLock<io::Result<RunningPair>> =
            LazyLock::new(|| RunningPair::resolve(&env::current_exe()?));
        RUNNING
            .as_ref()
            .map_err(|error| io::Error::new(error.kind(), error.to_string()))
    }

    pub(crate) fn resolve(desktop: &Path) -> io::Result<Self> {
        let executable = desktop.canonicalize()?;
        let cli = if let Some(bin) = executable.parent()
            && bin.ends_with("Contents/MacOS")
        {
            bin.with_file_name("Helpers").join("kade").canonicalize()?
        } else {
            let sibling = executable.with_file_name("kade");
            match sibling.canonicalize() {
                Ok(path) => path,
                Err(error) if error.kind() == io::ErrorKind::NotFound => sibling,
                Err(error) => return Err(error),
            }
        };
        if cli == executable {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The CLI path points to the desktop",
            ));
        }
        Ok(Self {
            desktop: desktop.to_owned(),
            cli,
        })
    }

    pub(crate) fn desktop(&self) -> &Path {
        &self.desktop
    }

    pub(crate) fn cli(&self) -> &Path {
        &self.cli
    }
}

#[cfg(test)]
mod tests {
    use super::RunningPair;
    use std::{fs, io};

    #[test]
    fn an_incomplete_bundle_never_starts_the_desktop_as_its_cli() -> io::Result<()> {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir()?;
        let contents = directory.path().canonicalize()?.join("Kade.app/Contents");
        fs::create_dir_all(contents.join("MacOS"))?;
        let desktop = contents.join("MacOS/Kade");
        fs::write(&desktop, "desktop")?;
        let result = RunningPair::resolve(&desktop);
        assert_eq!(
            result.err().map(|e| e.kind()),
            Some(io::ErrorKind::NotFound)
        );
        fs::create_dir(contents.join("Helpers"))?;
        symlink(&desktop, contents.join("Helpers/kade"))?;
        let result = RunningPair::resolve(&desktop);
        assert_eq!(
            result.err().map(|e| e.kind()),
            Some(io::ErrorKind::InvalidData)
        );
        Ok(())
    }

    #[test]
    fn a_standalone_desktop_uses_its_sibling_cli() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let bin = directory.path().canonicalize()?;
        let desktop = bin.join("kade-desktop");
        fs::write(&desktop, [])?;
        let cli = bin.join("kade");
        let pair = RunningPair::resolve(&desktop)?;
        assert_eq!(pair.cli(), cli);

        fs::write(cli, "developer CLI")?;
        assert_eq!(fs::read_to_string(pair.cli())?, "developer CLI");
        Ok(())
    }
}
