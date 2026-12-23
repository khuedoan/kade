use kade_protocol::terminal::Activity;

pub(super) struct TabPresentation<'a> {
    pub(super) name: &'a str,
    pub(super) label: &'a str,
    pub(super) program: Option<&'a str>,
    pub(super) directory: Option<&'a str>,
}

/// Keep the dot and its text tied to the same pane, even in a split tab.
#[derive(Clone, Copy, Default)]
pub(crate) struct TabActivity<'report> {
    pub(crate) state: Activity,
    pub(crate) detail: &'report str,
}
