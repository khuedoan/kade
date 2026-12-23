//! Validate local folder paths from native macOS inputs.

use anyhow::{Context as _, Result, ensure};
use objc2_foundation::NSURL;
use std::path::{Path, PathBuf};

pub(super) struct LocalDirectory(String);

impl LocalDirectory {
    pub(super) fn from_url(url: &NSURL) -> Result<Self> {
        ensure!(
            url.isFileURL()
                && url.host().is_none_or(|host| {
                    let host = host.to_string();
                    host.is_empty() || host.eq_ignore_ascii_case("localhost")
                })
                && url.user().is_none()
                && url.password().is_none()
                && url.port().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url
                    .absoluteString()
                    .is_some_and(|text| !text.to_string().contains("%00"))
                && url.path().is_some_and(|path| {
                    let path = path.to_string();
                    path.starts_with('/') && !path.contains('\0')
                }),
            "Expected a local folder URL"
        );

        let path = url
            .filePathURL()
            .and_then(|url| url.to_file_path())
            .context("Cannot read the folder path")?;
        Self::from_path(path)
    }

    pub(super) fn from_text(text: String) -> Result<Self> {
        let path = if text == "~" {
            kade_paths::home()?
        } else if let Some(relative) = text.strip_prefix("~/") {
            kade_paths::home()?.join(relative.trim_start_matches('/'))
        } else {
            PathBuf::from(text)
        };
        Self::from_path(path)
    }

    fn from_path(path: PathBuf) -> Result<Self> {
        ensure!(path.is_absolute(), "Expected an absolute folder path");
        let path = path
            .into_os_string()
            .into_string()
            .ok()
            .context("Expected a UTF-8 folder path")?;
        ensure!(!path.contains('\0'), "The folder path contains a NUL byte");
        Ok(Self(path))
    }

    pub(super) fn into_path(self) -> String {
        self.0
    }

    pub(super) fn path(&self) -> &Path {
        Path::new(&self.0)
    }
}
