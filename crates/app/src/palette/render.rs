mod machines;

use crate::actions::{Command, Confirmation, HostAction, NameEntry, Page, Palette, PaletteItems};
use crate::activity::ActivityPanel;
use crate::components::buttons::Tool;
use crate::components::chrome::metrics;
use crate::components::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
use crate::components::{buttons, chrome, navigation, query_field};
use crate::settings::Settings;
use crate::sidebar::menu;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{Div, MouseButton, Pixels, Role, Window, div, point, px, rgb, rgba};
use kade_config::Prompt;
use kade_protocol::api::client::prompt::{Choice, Pick};
use std::sync::Arc;

fn selector_status(message: &str, color: u32) -> gpui::Stateful<Div> {
    caption(message.to_owned(), color)
        .id("picker-status")
        .role(Role::Status)
        .aria_label(message.to_owned())
}

fn caption(text: String, color: u32) -> Div {
    div()
        .px_3()
        .py_2()
        .text_sm()
        .text_color(rgb(color))
        .child(text)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RowKind {
    Inline,
    Stacked,
    Session,
    Action,
}

#[derive(Clone, Copy)]
pub(super) struct PickerRows {
    pub(super) kind: RowKind,
    pub(super) anchored: bool,
    extra_height: f32,
}

impl PickerRows {
    const ACTION_HEIGHT: f32 = if metrics::TOUCH {
        metrics::TOUCH_TARGET
    } else {
        34.
    };
    pub(super) fn new(palette: &Palette, pick: Option<&Pick>) -> Self {
        let kind = match &palette.page {
            Page::Sessions(_) => RowKind::Session,
            Page::Commands(_)
            | Page::PaneActions(_)
            | Page::SidebarActions { .. }
            | Page::TabActions { .. } => RowKind::Action,
            Page::Devices(_)
            | Page::Activity
            | Page::Hosts(HostAction::Forget, _)
            | Page::PortForwards(None)
            | Page::SessionForwards(_)
            | Page::Services { .. } => RowKind::Stacked,
            _ if pick.is_some_and(has_subtitle) => RowKind::Stacked,
            _ => RowKind::Inline,
        };
        Self {
            kind,
            anchored: palette.anchor().is_some(),
            extra_height: if pick.is_some() { 94. } else { 0. },
        }
    }

    pub(super) fn page_size(self, w: &Window) -> usize {
        let available = f32::from(w.viewport_size().height) - 137. - self.extra_height;
        navigation::slots(available, self.height()).clamp(1, 9)
    }

    pub(super) const fn height(self) -> f32 {
        match (self.anchored, self.kind) {
            (true, _) if !metrics::TOUCH => 28.,
            (_, RowKind::Stacked) if metrics::TOUCH => 56.,
            (_, RowKind::Stacked) => 50.,
            _ => Self::ACTION_HEIGHT,
        }
    }
}

fn has_subtitle(pick: &Pick) -> bool {
    pick.items.iter().any(|item| {
        matches!(
            item,
            Choice::Item {
                subtitle: Some(_),
                ..
            }
        )
    })
}

struct MenuSize {
    width: Pixels,
    height: Pixels,
    rows: PickerRows,
}

impl MenuSize {
    fn new(palette: &Palette, w: &Window, pick: Option<&Pick>, count: usize) -> Self {
        let rows = PickerRows::new(palette, pick);

        let width = match (rows.anchored, rows.kind) {
            (true, _) if matches!(palette.page, Page::SidebarOptions { .. }) => 200.,
            (true, _) => 238.,
            (false, _) if matches!(palette.page, Page::Entry(_)) => 330.,
            (false, _)
                if matches!(
                    palette.page,
                    Page::Hosts(HostAction::Open, _)
                        | Page::Devices(_)
                        | Page::Answer(Confirmation::Revoke(_))
                ) =>
            {
                610.
            }
            (false, _) if palette.machine_form() => 386.,
            (false, RowKind::Stacked) => 520.,
            (false, _) => 478.,
        };
        Self {
            width: (w.viewport_size().width - px(24.)).clamp(px(1.), px(width)),
            height: px(rows.height()) * rows.page_size(w).min(count),
            rows,
        }
    }
}

impl Desktop {
    fn menu_overlay(&self, anchored: bool, w: &Window, cx: &Context<Self>) -> Div {
        let dismiss = || {
            cx.listener(|app, _, _, cx| {
                app.overlay
                    .dismiss_palette(&mut app.workspace, &mut app.input);
                cx.stop_propagation();
                cx.notify();
            })
        };

        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, dismiss())
            .when(anchored, |root| {
                root.on_mouse_down(MouseButton::Right, dismiss())
            })
            .when(!anchored, |root| {
                let opacity = 0x62;
                let top = if self.sidebar.compact_layout(Self::window_width(w)) {
                    chrome::COMPACT_TOOLBAR_HEIGHT
                } else {
                    WINDOW_CONTROLS_HEIGHT
                };

                root.bg(rgba((self.settings.ui().overlay << 8) | opacity))
                    .flex()
                    .flex_col()
                    .items_center()
                    .pt(px(top + 8.))
            })
    }

    fn menu_panel(
        &self,
        palette: &Palette,
        prompt: Option<&Prompt>,
        size: &MenuSize,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let ui = self.settings.ui();
        let anchored = palette.anchor().is_some();
        let input = self.palette_input(palette, prompt, w, cx);

        let tab_label = match &palette.page {
            Page::TabActions { target, .. } => target
                .owner(self, cx)
                .and_then(|owner| owner.workspace.tab_action_label(&owner.settings, target.id))
                .map(str::to_owned),
            _ => None,
        };
        let header_height = if tab_label.is_some() { 28. } else { 0. };
        let viewport = w.viewport_size();

        chrome::dialog(ui, ui.surface)
            .occlude()
            .w(size.width)
            .when_some(palette.anchor(), |panel, anchor| {
                let max_x = (viewport.width - size.width - px(4.)).max(px(0.));
                let max_y = (viewport.height
                    - size.height.max(px(size.rows.height()))
                    - px(header_height + 16.))
                .max(px(0.));

                let origin = match palette.page {
                    Page::PaneActions(_) => {
                        point(anchor.x + px(14.) - size.width, anchor.y + px(16.))
                    }
                    Page::SidebarOptions { .. } => {
                        let y = anchor.y - size.height - px(3. * metrics::STEP);
                        point(anchor.x, y.max(px(metrics::STEP)))
                    }
                    _ => anchor,
                };

                panel
                    .absolute()
                    .left(origin.x.clamp(px(0.), max_x))
                    .top(origin.y.min(max_y))
            })
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .when(palette.script_prompt().is_some(), |panel| {
                panel.child(
                    div()
                        .px_3()
                        .pt_2()
                        .text_xs()
                        .text_color(rgb(ui.accent))
                        .child(format!(
                            "Reply to {}. Never enter secrets.",
                            self.workspace.host_display_name()
                        )),
                )
            })
            .when_some(
                self.workspace.machine_header(&self.settings, palette, cx),
                ParentElement::child,
            )
            .when(palette.sharing(), |panel| {
                panel.child(
                    selector_status(
                        "Paired devices can view and control your terminals.",
                        ui.text,
                    )
                    .text_xs()
                    .pt_0()
                    .whitespace_normal(),
                )
            })
            .when_some(prompt, |panel, prompt| {
                panel.child(caption(prompt.label().to_owned(), ui.title))
            })
            .when(
                !anchored
                    && (palette.has_query() || palette.sharing())
                    && !matches!(prompt, Some(Prompt::Confirm(_))),
                |panel| panel.child(input),
            )
            .when(anchored && palette.pane_menu(), |panel| {
                panel.child(query_field::menu_input(&self.focus, &palette.query, cx))
            })
            .when_some(palette.scan_frame(), |panel, frame| {
                panel.child(Self::camera_preview(frame, w))
            })
            .when_some(self.device_header(palette, w), ParentElement::child)
            .when_some(tab_label, |panel, label| {
                panel.child(
                    div()
                        .h(px(header_height))
                        .px_3()
                        .flex()
                        .items_center()
                        .border_b_1()
                        .border_color(rgb(ui.edge))
                        .text_xs()
                        .text_color(rgb(ui.muted))
                        .child(div().min_w_0().truncate().child(label)),
                )
            })
    }

    pub(crate) fn command_menu(&mut self, w: &Window, cx: &Context<Self>) -> Option<Div> {
        let palette = self.overlay.palette.as_ref()?;
        if matches!(palette.page, Page::FindText { .. } | Page::SidebarFilter) {
            return None;
        }
        let (items, files) = match &palette.page {
            Page::FileLinks(files) => (
                Vec::new(),
                files
                    .matching(&palette.query.as_str().trim().to_lowercase())
                    .cloned()
                    .collect::<Vec<_>>(),
            ),
            _ => (self.palette_items(palette, w, cx), Vec::new()),
        };
        let selected_index = palette.selected_row(&items);
        let selection = selected_index
            .filter(|&i| {
                (palette.selected != i || palette.target.is_none())
                    && !matches!(palette.page, Page::SidebarOptions { .. })
                    && !palette.machine_form()
            })
            .map(|i| (i, items[i].0.clone()));

        let menu = self.menu_rows(palette, items, files, selected_index, w, cx);
        if let Some((index, target)) = selection {
            self.overlay.palette.as_mut()?.select(index, Some(target));
        }
        Some(menu)
    }

    fn menu_rows(
        &self,
        palette: &Palette,
        items: PaletteItems<'_>,
        files: Vec<Arc<str>>,
        selected_index: Option<usize>,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let ui = self.settings.ui();
        let prompt = palette.action_prompt(&self.settings.config);
        let pick = match prompt {
            Some(Prompt::Choice { pick, .. }) => Some(pick),
            _ => None,
        };

        let item_count = items.len().max(files.len());
        let has_items = item_count > 0;
        let status = |message: &str| selector_status(message, ui.muted);
        let machine_form = palette.machine_form();
        let notice = if !items.is_empty() && selected_index.is_none() {
            Some("Selection unavailable. Use ↑ or ↓ to choose again.")
        } else {
            palette
                .notice
                .as_deref()
                .filter(|_| has_items && !machine_form)
        };

        let size = MenuSize::new(palette, w, pick.map(AsRef::as_ref), item_count);
        let mut submit = None;
        let list = if machine_form {
            self.machine_footer(palette, has_items, cx)
                .into_any_element()
        } else if has_items {
            match (&palette.page, pick) {
                (Page::ActionPrompt(state), Some(pick)) => {
                    let indices: Vec<_> = items
                        .into_iter()
                        .filter_map(|(command, ..)| match command {
                            Command::AnswerPrompt(index) => Some(index),
                            _ => None,
                        })
                        .collect();
                    submit = selected_index.and_then(|index| indices.get(index).copied());

                    Self::prompt_list(
                        ui,
                        Arc::clone(pick),
                        indices,
                        palette,
                        state,
                        size.rows.height(),
                        cx,
                    )
                }
                (Page::FileLinks(_), _) => Self::file_link_list(ui, files, palette, cx),
                (Page::SidebarOptions { entries, .. }, _) => menu::list(
                    Arc::clone(entries),
                    palette,
                    selected_index,
                    size.rows.height(),
                    cx,
                ),
                _ => palette.command_list(items, selected_index, size.rows, cx),
            }
            .h(size.height)
            .into_any_element()
        } else {
            let error = match palette.page {
                Page::Entry(NameEntry::Session(id)) => self
                    .workspace
                    .checked_session_save(id, palette.query.as_str().trim())
                    .err(),
                _ => None,
            };
            let message =
                error.map_or_else(|| palette.empty_status(&self.activity), |e| e.to_string());
            status(&message).text_center().py_3().into_any_element()
        };

        let footer = match (&palette.page, pick) {
            (Page::ActionPrompt(state), Some(pick)) if pick.multiple || pick.confirm.is_some() => {
                Some(self.choice_footer(pick, state.checked.len(), submit, cx))
            }
            (Page::Activity, _) if has_items => self
                .activity
                .unavailable_notice()
                .map(|message| caption(message, ui.muted).text_xs()),
            _ => None,
        };

        let panel = self
            .menu_panel(palette, prompt, &size, w, cx)
            .when_some(notice, |panel, notice| panel.child(status(notice)))
            .child(div().p(px(5.)).child(list))
            .when_some(footer, ParentElement::child);
        self.menu_overlay(palette.anchor().is_some(), w, cx)
            .child(panel)
    }

    fn palette_input(
        &self,
        palette: &Palette,
        prompt: Option<&Prompt>,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let ui = self.settings.ui();
        let field = div()
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(metrics::LABEL))
            .mx(px(metrics::FIELD_INSET))
            .mt(px(metrics::FIELD_INSET))
            .mb(px(3.))
            .h(px(metrics::ROW_HEIGHT))
            .px(px(10.))
            .bg(rgba((ui.text << 8) | 0x20))
            .rounded(px(12.));
        if palette.sharing() {
            return self.invite_field(field, palette, w, cx);
        }
        let placeholder = match prompt {
            _ if palette.answering() => "Reply to SSH and press Enter…",
            Some(Prompt::Text { placeholder, .. }) => {
                placeholder.as_deref().unwrap_or("Enter a value…")
            }
            Some(Prompt::Choice { pick, .. }) => {
                pick.placeholder.as_deref().unwrap_or("Filter choices…")
            }
            _ => palette.page.placeholder(),
        };

        field
            .when_some(
                match &palette.page {
                    Page::Tabs { session, .. } => {
                        session.and_then(|id| self.workspace.catalog().session_name(id))
                    }
                    _ => None,
                },
                |input, name| {
                    input.child(
                        div()
                            .max_w(px(120.))
                            .truncate()
                            .text_xs()
                            .text_color(rgb(ui.muted))
                            .child(name.to_owned()),
                    )
                },
            )
            .child(buttons::icon("search", metrics::ICON - 1., ui.muted))
            .child(query_field::editor(
                "picker-query",
                placeholder,
                self.workspace
                    .current_title(&self.settings, palette)
                    .unwrap_or(placeholder),
                ui,
                palette,
                cx,
            ))
            .when(self.workspace.view().can_scan(palette), |input| {
                input.child(self.scan_button(palette, cx))
            })
            .when(
                matches!(palette.page, Page::Tabs { .. }) && self.workspace.can_add_tab(),
                |input| {
                    input.child(div().id("picker-actions").child(self.tool_button(
                        ui,
                        Tool::NewTab,
                        cx,
                    )))
                },
            )
    }

    fn device_header(&self, palette: &Palette, w: &Window) -> Option<Div> {
        let ui = self.settings.ui();
        match &palette.page {
            Page::Share { show_qr: true, .. } => {
                let invite = palette.page.active_invite();
                if invite.is_none() && !palette.creating_invite() {
                    return None;
                }
                let side = qr_size(w)?;
                Some(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(side)
                        .when_some(invite, |area, invite| {
                            area.child(invitation_code(Arc::clone(&invite.qr), side))
                        }),
                )
            }
            Page::Answer(Confirmation::Forget(_, label)) => {
                Some(caption(format!("Forget {label}?"), ui.title))
            }
            Page::Answer(Confirmation::Restart(update)) => {
                let title = if update.required() {
                    "Restart the local server to connect?"
                } else {
                    "Restart the local server to use this build?"
                };
                Some(div()
                    .child(caption(title.into(), ui.title))
                    .child(caption("Save your work first. A restart stops programs in local terminals, disconnects other clients and clears Undo.".into(), ui.muted).pt_0().whitespace_normal()))
            }
            Page::Answer(Confirmation::Revoke(id)) => Some(
                div()
                    .child(caption("Revoke access to this machine?".into(), ui.title))
                    .child(caption(id.to_string(), ui.muted).text_xs())
                    .child(caption(
                        "This disconnects the device and cancels pending invitations.".into(),
                        ui.muted,
                    )),
            ),
            _ => None,
        }
    }
}

impl WorkspaceView {
    fn current_title(&self, settings: &Settings, palette: &Palette) -> Option<&str> {
        match &palette.page {
            Page::Entry(NameEntry::Session(Some(id))) => self.catalog().session_name(*id),
            Page::Entry(NameEntry::Pane(id)) => {
                self.panes().get(id).map(|pane| self.pane_label(pane))
            }
            Page::Entry(NameEntry::Tab(target)) => self.tab_action_label(settings, *target),
            _ => None,
        }
    }
}

fn qr_size(w: &Window) -> Option<Pixels> {
    let viewport = w.viewport_size();
    let side = (viewport.height - px(245.))
        .min(viewport.width - px(64.))
        .min(px(260.));
    (side >= px(120.)).then_some(side)
}

fn invitation_code(qr: Arc<Vec<Vec<bool>>>, available: Pixels) -> impl IntoElement {
    use gpui::{Bounds, canvas, fill, size};
    // Leave a four-module quiet zone on all sides.
    let width = qr.len() + 8;
    let unit = px((f32::from(available)
        / f32::from(u16::try_from(width).expect("QR width fits u16")))
    .floor()
    .max(1.));
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            window.paint_quad(fill(bounds, rgb(0x00ff_ffff)));
            for (y, row) in qr.iter().enumerate() {
                for (x, dark) in row.iter().enumerate() {
                    if *dark {
                        let origin = bounds.origin + point(unit * (x + 4), unit * (y + 4));
                        window.paint_quad(fill(
                            Bounds::new(origin, size(unit, unit)),
                            rgb(0x0000_0000),
                        ));
                    }
                }
            }
        },
    )
    .size(unit * width)
}

impl Palette {
    fn empty_status(&self, activity: &ActivityPanel) -> String {
        if self.connecting() {
            return "Connecting…".into();
        }
        if matches!(self.page, Page::Activity)
            && self.notice.is_none()
            && let Some(message) = activity.empty_notice()
        {
            return message;
        }
        self.empty_message().to_owned()
    }
}
