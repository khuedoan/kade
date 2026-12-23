use super::host::Header;
use super::minimap::PaneMinimap;
use super::tooltip::TabTooltip;
use crate::components::chrome::{ActivityIndicator, Pressable as _, metrics};
use crate::tabs::drag::{TabDrag, TabTarget};
use crate::tabs::list::ListedTab;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use kade_protocol::WindowId;
use std::borrow::Cow;

pub(super) fn listed(app: &Desktop) -> Vec<ListedTab<'_>> {
    app.workspace
        .listed_tabs(&app.settings, app.workspace.preferences().session_scope)
}

pub(super) fn activity<'a>(
    app: &'a Desktop,
    row: &ListedTab<'_>,
    ui: Ui,
) -> Option<(ActivityIndicator, &'a str)> {
    let report = row
        .index
        .map(|index| {
            app.workspace
                .tab_activity(&app.settings, &app.workspace.tabs()[index])
        })
        .or_else(|| {
            row.hosted
                .map(|tab| app.workspace.hosted_tab_activity(&app.settings, tab))
        })?;

    Some((
        app.settings.tab_activity_indicator(ui, report.state)?,
        report.detail,
    ))
}

#[derive(PartialEq)]
pub(super) struct Item<'tab> {
    target: WindowId,
    label: Cow<'tab, str>,
    path: Option<Cow<'tab, str>>,
    prefix: &'static str,
    symbol: &'static str,
    minimap: Option<PaneMinimap<'tab>>,
    activity: Option<(ActivityIndicator, Cow<'tab, str>)>,
    selected: bool,
    can_close: bool,
    drag: TabDrag,
}
