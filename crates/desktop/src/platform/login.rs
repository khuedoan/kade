use anyhow::Result;

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Preference {
    Enabled,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    any(target_os = "ios", target_os = "android"),
    expect(dead_code, reason = "Mobile platforms have no login items")
)]
pub(crate) enum Status {
    Enabled,
    Disabled,
    #[cfg(target_os = "macos")]
    RequiresApproval,
}

pub(crate) trait Registration {
    fn status(&self) -> Result<Status>;
    fn set(&self, preference: Preference) -> Result<Status>;
}

pub(crate) fn desktop() -> Result<Box<dyn Registration>> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    anyhow::bail!("Login items are unavailable on mobile devices");
    #[cfg(target_os = "macos")]
    return Ok(Box::new(macos::desktop()?));
    #[cfg(target_os = "linux")]
    return Ok(Box::new(linux::desktop()?));
}
