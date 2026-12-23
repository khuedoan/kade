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
    #[cfg(target_os = "macos")]
    return Ok(Box::new(macos::desktop()?));
    #[cfg(target_os = "linux")]
    return Ok(Box::new(linux::desktop()?));
}
