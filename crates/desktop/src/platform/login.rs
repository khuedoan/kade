use anyhow::Result;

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
