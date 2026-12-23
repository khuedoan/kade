use super::sections::Disclosure;
use crate::components::buttons;
use crate::components::chrome::metrics;
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{Div, Stateful, px};

pub(super) const ROW_BUTTON: f32 = metrics::TAB_ICON;

pub(super) fn toggle(ui: Ui, disclosure: Disclosure, group: &'static str) -> Stateful<Div> {
    let (icon, label) = match disclosure {
        Disclosure::Collapsed => ("chevron-right", "Expand group"),
        Disclosure::Expanded => ("chevron-down", "Collapse group"),
    };

    buttons::toolbar_button(ui, "toggle-group", icon, label)
        .size(px(ROW_BUTTON))
        .flex_shrink_0()
        .when(matches!(disclosure, Disclosure::Expanded), |button| {
            button
                .opacity(0.)
                .group_hover(group, |style| style.opacity(1.))
        })
}
