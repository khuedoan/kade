use super::content;
use anyhow::{Context as _, Result, bail, ensure};
use gpui::RenderImage;
use kade_preview::navigation::Step;
#[cfg(target_os = "macos")]
use std::env;
use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub(super) struct Pdf {
    path: Arc<tempfile::TempPath>,
    page: u32,
    count: u32,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum PageChange {
    First,
    Last,
    By(Step),
}

impl Pdf {
    pub(super) fn load(bytes: &[u8]) -> Result<Self> {
        use std::io::Write as _;

        let mut input = tempfile::NamedTempFile::new()?;
        input.write_all(bytes)?;
        let path = input.into_temp_path();

        let info = run_pdf(&path, None, 1024 * 1024)?;
        let count = page_count(&info)?;

        Ok(Self {
            path: Arc::new(path),
            page: 1,
            count,
        })
    }

    pub(super) const fn page(&self) -> u32 {
        self.page
    }

    pub(super) const fn count(&self) -> u32 {
        self.count
    }

    pub(super) fn restore_page(&mut self, previous: u32) -> bool {
        self.page = previous.min(self.count);
        self.page != 1
    }

    pub(super) fn destination(&self, change: PageChange) -> Option<u32> {
        let page = match change {
            PageChange::First => 1,
            PageChange::Last => self.count,
            PageChange::By(Step::Previous) => self.page.checked_sub(1)?,
            PageChange::By(Step::Next) => self.page.checked_add(1)?,
        };

        (page != self.page && (1..=self.count).contains(&page)).then_some(page)
    }

    pub(super) fn turn(&mut self, change: PageChange) -> bool {
        let Some(page) = self.destination(change) else {
            return false;
        };

        self.page = page;
        true
    }

    pub(super) fn render(&self) -> Result<Arc<RenderImage>> {
        let image = run_pdf(&self.path, Some(self.page), 12 * 1024 * 1024)?;
        Ok(content::render_image(kade_preview::raster(
            &image,
            image::ImageFormat::Png,
        )?))
    }
}

fn page_count(info: &[u8]) -> Result<u32> {
    String::from_utf8_lossy(info)
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("Pages:"))
        .and_then(|value| value.trim().parse().ok())
        .filter(|count| (1..=i32::MAX as u32).contains(count))
        .context("Cannot read the PDF page count")
}

#[cfg(target_os = "macos")]
fn bundled_helper(executable: &Path) -> Option<PathBuf> {
    let contents = executable.parent()?.parent()?;
    if !executable.is_absolute()
        || !executable.ends_with("Contents/MacOS/Kade")
        || contents.parent()?.extension()? != "app"
    {
        return None;
    }

    Some(contents.join("Helpers/KadePDF"))
}

fn poppler(page: Option<u32>) -> Command {
    let Some(page) = page else {
        return Command::new("pdfinfo");
    };

    let page = page.to_string();
    let mut command = Command::new("pdftoppm");
    command.args([
        "-f",
        &page,
        "-l",
        &page,
        "-singlefile",
        "-scale-to",
        "1600",
        "-png",
    ]);

    command
}

#[cfg(target_os = "macos")]
fn mac_command(page: Option<u32>) -> Result<Command> {
    let Some(helper) = bundled_helper(&env::current_exe()?.canonicalize()?) else {
        return Ok(poppler(page));
    };

    let path = helper
        .canonicalize()
        .context("Cannot find the Kade PDF helper")?;
    ensure!(
        path == helper,
        "Expected the PDF helper inside the Kade app"
    );

    let mut command = Command::new(helper);
    if let Some(page) = page {
        command.arg("page").arg(page.to_string());
    } else {
        command.arg("count");
    }

    Ok(command)
}

fn run_pdf(input: &Path, page: Option<u32>, limit: u64) -> Result<Vec<u8>> {
    use std::io::{Read as _, Seek as _};

    #[cfg(target_os = "macos")]
    let mut command = mac_command(page)?;
    #[cfg(not(target_os = "macos"))]
    let mut command = poppler(page);

    let mut output = tempfile::tempfile()?;
    let child = command
        .arg(input)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(output.try_clone()?)
        .stderr(Stdio::null())
        .spawn();

    let program = Path::new(command.get_program());
    let tool = program.display();
    let mut child = child.with_context(|| {
        if program.is_absolute() {
            "Cannot start the Kade PDF helper".to_owned()
        } else {
            format!("Cannot start {tool}. Install Poppler to preview PDFs.")
        }
    })?;

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                ensure!(
                    status.success(),
                    "Cannot read this PDF. It may be damaged or password protected."
                );
                break;
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            result => {
                child
                    .kill()
                    .with_context(|| format!("Cannot stop {tool}"))?;
                child
                    .wait()
                    .with_context(|| format!("Cannot reap {tool}"))?;

                result?;
                bail!("PDF preview timed out");
            }
        }
    }

    output.rewind()?;
    let mut bytes = Vec::new();
    output.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "PDF preview output is too large"
    );

    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::{PageChange, Pdf};
    use kade_preview::navigation::Step;
    use std::sync::Arc;

    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_bundled_desktop_uses_the_adjacent_pdf_helper() {
        use std::path::{Path, PathBuf};

        assert_eq!(
            super::bundled_helper(Path::new("/My Apps/Atlas.app/Contents/MacOS/Kade")),
            Some(PathBuf::from("/My Apps/Atlas.app/Contents/Helpers/KadePDF"))
        );

        for path in [
            "/target/release/kade-desktop",
            "/Applications/Kade.app/Contents/MacOS/other",
            "/tmp/Contents/MacOS/Kade",
            "Atlas.app/Contents/MacOS/Kade",
        ] {
            assert!(super::bundled_helper(Path::new(path)).is_none(), "{path}");
        }
    }

    #[test]
    fn page_controls_stop_at_both_ends_and_skip_the_current_page() -> anyhow::Result<()> {
        let mut pdf = Pdf {
            path: Arc::new(tempfile::NamedTempFile::new()?.into_temp_path()),
            page: 1,
            count: 3,
        };

        for (change, target) in [
            (PageChange::By(Step::Previous), None),
            (PageChange::First, None),
            (PageChange::By(Step::Next), Some(2)),
            (PageChange::Last, Some(3)),
            (PageChange::By(Step::Next), None),
            (PageChange::Last, None),
            (PageChange::By(Step::Previous), Some(2)),
            (PageChange::First, Some(1)),
        ] {
            let before = pdf.page();
            assert_eq!(pdf.destination(change), target, "{change:?} at {before}");
            assert_eq!(pdf.turn(change), target.is_some(), "{change:?} at {before}");
            assert_eq!(
                pdf.page(),
                target.unwrap_or(before),
                "{change:?} at {before}"
            );
        }

        Ok(())
    }

    #[test]
    fn reads_the_page_count_after_untrusted_metadata() {
        assert_eq!(
            super::page_count(b"Title: x\nPages: 300\nPages:  2\r\nSize: 3").unwrap(),
            2
        );

        for invalid in [
            "",
            "Pages: 0",
            "Pages: -1",
            "Pages: 2147483648",
            "Pages: unknown",
        ] {
            assert!(super::page_count(invalid.as_bytes()).is_err(), "{invalid}");
        }
    }
}
