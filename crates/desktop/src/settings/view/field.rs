use super::super::edit::Rgb;
use super::{Field, Notice, SettingsView};
use crate::components::chrome::metrics;
use crate::components::query_field::{self, FieldOwner, FieldRef};
use crate::query::{Change, Edit, EditKind, Privacy};
use crate::theme::Ui;
use anyhow::{Result, ensure};
use gpui::prelude::*;
use gpui::{Context, Div, KeyDownEvent, Role, Stateful, Window, div, px, rgb};
use kade_config::Terminal;

impl Field {
    const fn id(self) -> &'static str {
        match self {
            Self::Search => "settings-search",
            Self::Family => "settings-font-family",
            Self::Color => "settings-color-hex",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Search => "Search settings",
            Self::Family => "Font family",
            Self::Color => "Hex color",
        }
    }

    const fn placeholder(self) -> &'static str {
        match self {
            Self::Search => "Search settings",
            Self::Family => "Default font",
            Self::Color => "#RRGGBB",
        }
    }
}

impl SettingsView {
    fn edit_field(&mut self, field: Field) {
        let value = self.fields[field.index()].as_str();
        let result = match (field, &mut self.draft) {
            (Field::Search, _) => {
                self.scroll.set_offset(gpui::Point::default());
                return;
            }
            (_, None) => return,
            (Field::Color, Some(draft)) => {
                Rgb::try_from(value).map(|rgb| draft.set_color(self.appearance, self.color, rgb))
            }
            (Field::Family, Some(draft)) => draft.set_font_family(value.trim()),
        };
        self.notice = result.err().map(|error| Notice::Error(error.to_string()));
    }

    pub(super) fn validate_fields(&self) -> Result<()> {
        Rgb::try_from(self.query(Field::Color).as_str())?;
        let family = self.query(Field::Family).as_str();
        ensure!(
            family.trim().is_empty() || Terminal::valid_font_family(family),
            "Enter a valid terminal font family."
        );
        Ok(())
    }

    pub(super) fn field(
        &self,
        field: Field,
        ui: Ui,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let query = self.query(field);
        let focus = &self.field_focus[field.index()];
        let focused = focus.is_focused(window);
        div()
            .id(field.id())
            .debug_selector(move || field.id().to_owned())
            .role(Role::TextInput)
            .aria_label(field.label())
            .aria_value(query.display().to_owned())
            .track_focus(focus)
            .on_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
                let key = &event.keystroke;
                if key.key != "f" || !super::is_primary(key) {
                    query_field::key(view, field, key, cx);
                }
            }))
            .min_w_0()
            .h(px(32.))
            .px_2()
            .flex()
            .items_center()
            .border_1()
            .border_color(rgb(if focused { ui.focus } else { ui.edge }))
            .bg(rgb(ui.canvas))
            .rounded(px(metrics::FIELD_RADIUS))
            .child(query_field::layer(
                ui,
                field,
                query,
                field.placeholder(),
                false,
                cx,
            ))
    }
}

impl FieldOwner for SettingsView {
    type Field = Field;

    fn field_ref(&self, field: Field) -> Option<FieldRef<'_>> {
        (!self.theme_flow.active()).then(|| FieldRef {
            query: self.query(field),
            focus: &self.field_focus[field.index()],
            privacy: Privacy::Normal,
        })
    }

    fn edit(&mut self, field: Field, edit: Edit<'_>, cx: &mut Context<Self>) {
        if self.recording.take().is_some() {
            self.notice = None;
        }
        let query = &mut self.fields[field.index()];
        let changed = match query.edit(edit) {
            None => false,
            Some(Change::Restored) => true,
            Some(Change::Replace { range, text, kind }) => {
                let deleting = kind != EditKind::Paste && text.is_empty();
                let text: String = text
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(160)
                    .collect();
                (deleting || !text.is_empty())
                    && query.as_str().len() - range.len() + text.len() <= 640
                    && query.replace(range, &text, kind, Privacy::Normal)
            }
        };
        if changed {
            self.edit_field(field);
        }
        cx.notify();
    }
}
