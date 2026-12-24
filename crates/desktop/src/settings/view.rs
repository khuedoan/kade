mod appearance;
mod cursor;
mod field;
mod font;
mod general;
mod preview;
mod render;
mod shortcuts;
mod theme;
mod widgets;

use super::edit::{ColorSlot, Draft, Edits};
use super::{Input, Loaded, open_config, reload, system_light};
use crate::platform::login;
use crate::query::{Edit, Query};
use crate::window::{APP_ID, Desktop};
use anyhow::Result;
use gpui::prelude::*;
use gpui::{
    Bounds, Context, FocusHandle, Global, KeyDownEvent, Keystroke, ScrollHandle, TitlebarOptions,
    Window, WindowBounds, WindowHandle, WindowOptions, px, size,
};
use kade_config::Terminal;
use kade_config::commands::Builtin;
use kade_config::theme::{Appearance, Theme};
use std::array;
use std::path::PathBuf;

enum SettingsWindow {
    Opening,
    Open(WindowHandle<SettingsView>),
}

impl Global for SettingsWindow {}

pub(crate) fn open_settings(cx: &mut Context<Desktop>) -> Result<()> {
    match cx.try_global::<SettingsWindow>() {
        Some(SettingsWindow::Opening) => return Ok(()),
        Some(SettingsWindow::Open(handle)) => {
            let handle = *handle;
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                return Ok(());
            }
        }
        None => {}
    }

    let directory = kade_paths::config()?;
    cx.set_global(SettingsWindow::Opening);
    let bounds = Bounds::centered(None, size(px(880.), px(676.)), cx);
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(392.), px(460.))),
            app_id: Some(APP_ID.into()),
            titlebar: Some(TitlebarOptions {
                title: Some("Settings".into()),
                ..TitlebarOptions::default()
            }),
            ..WindowOptions::default()
        },
        move |window, cx| cx.new(|cx| SettingsView::new(directory, login::desktop(), window, cx)),
    );
    cx.spawn(async move |desktop, cx| match opening.await {
        Ok(handle) => cx.update(|cx| cx.set_global(SettingsWindow::Open(handle))),
        Err(error) => cx.update(|cx| {
            cx.remove_global::<SettingsWindow>();
            drop(desktop.update(cx, |app, cx| {
                app.feedback
                    .show(format!("Cannot open settings. {error:#}"), cx);
            }));
        }),
    })
    .detach();
    Ok(())
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Section {
    General,
    #[default]
    Appearance,
    Font,
    Cursor,
    Shortcuts,
}

impl Section {
    const ALL: [Self; 5] = [
        Self::General,
        Self::Appearance,
        Self::Font,
        Self::Cursor,
        Self::Shortcuts,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Cursor => "Cursor",
            Self::Appearance => "Appearance",
            Self::Font => "Font",
            Self::Shortcuts => "Shortcuts",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Search,
    Family,
    Color,
}

impl Field {
    const fn index(self) -> usize {
        match self {
            Self::Search => 0,
            Self::Family => 1,
            Self::Color => 2,
        }
    }
}

enum Notice {
    Error(String),
    Status(&'static str),
}

struct SettingsView {
    directory: PathBuf,
    general: general::General,
    draft: Option<Draft>,
    notice: Option<Notice>,
    section: Section,
    appearance: Appearance,
    color: ColorSlot,
    fields: [Query; 3],
    field_focus: [FocusHandle; 3],
    recorder_focus: FocusHandle,
    recording: Option<Builtin>,
    record_by: shortcuts::RecordBy,
    scroll: ScrollHandle,
    preview: preview::Preview,
    theme_flow: theme::Flow,
}

impl SettingsView {
    fn new(
        directory: PathBuf,
        login: Result<Box<dyn login::Registration>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            directory,
            general: general::General::new(login),
            draft: None,
            notice: None,
            section: Section::default(),
            appearance: if system_light(window) {
                Appearance::Light
            } else {
                Appearance::Dark
            },
            color: ColorSlot::Background,
            fields: array::from_fn(|_| Query::default()),
            field_focus: array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            recorder_focus: cx.focus_handle(),
            recording: None,
            record_by: shortcuts::RecordBy::KeyName,
            scroll: ScrollHandle::new(),
            preview: preview::Preview::default(),
            theme_flow: theme::Flow::Idle,
        };
        view.load(window);
        view.field_focus[Field::Search.index()].focus(window, cx);

        let entity = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            entity.update(cx, Self::can_close).unwrap_or(true)
        });
        for (index, focus) in view.field_focus.iter().enumerate() {
            cx.on_blur(focus, window, move |view, _, cx| {
                view.fields[index].blur();
                cx.notify();
            })
            .detach();
        }
        cx.on_blur(&view.recorder_focus, window, |view, _, cx| {
            if view.recording.take().is_some() {
                view.notice = None;
                cx.notify();
            }
        })
        .detach();
        cx.observe_window_activation(window, |view, window, cx| {
            if window.is_window_active() {
                view.general.refresh();
            } else {
                for field in &mut view.fields {
                    field.blur();
                }
            }
            cx.notify();
        })
        .detach();
        cx.observe_window_appearance(window, |_, _, cx| cx.notify())
            .detach();
        if cx.try_global::<Loaded>().is_some() {
            cx.observe_global_in::<Loaded>(window, |view, window, cx| {
                if !view.dirty() && view.recording.is_none() && !view.theme_flow.active() {
                    view.load(window);
                }
                cx.notify();
            })
            .detach();
        }
        view
    }

    fn load(&mut self, window: &Window) {
        let result =
            Input::read(&self.directory).and_then(|input| Draft::try_new(&input.lua, input.edits));
        match result {
            Ok(draft) => {
                let first_load = self.draft.is_none();
                self.draft = Some(draft);
                if first_load {
                    self.use_active_scheme(window);
                } else {
                    self.sync_color();
                }
                self.sync_family();
                if matches!(self.notice, Some(Notice::Error(_))) {
                    self.notice = None;
                }
            }
            Err(error) => self.notice = Some(Notice::Error(format!("{error:#}"))),
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        let result = self.validate_fields().and_then(|()| {
            if let Some(theme) = self.theme_flow.preview() {
                let mut edits = draft.edits.clone();
                edits.apply_theme(self.appearance, theme)?;
                edits.save(&self.directory, &draft.saved)
            } else {
                draft.edits.save(&self.directory, &draft.saved)
            }
        });
        match result {
            Ok(draft) => {
                self.theme_flow = theme::Flow::Idle;
                self.draft = Some(draft);
                self.sync_color();
                self.sync_family();
                self.notice = Some(Notice::Status("Settings saved."));
                if cx.try_global::<Loaded>().is_some() {
                    reload(cx);
                }
            }
            Err(error) => {
                let message = format!("{error:#}");
                if let theme::Flow::Preview { error, .. } = &mut self.theme_flow {
                    *error = Some(message);
                } else {
                    self.notice = Some(Notice::Error(message));
                }
            }
        }

        cx.notify();
    }

    fn dirty(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|draft| draft.edits != draft.saved || self.validate_fields().is_err())
    }

    fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.dirty() {
            self.notice = Some(Notice::Status(
                "Save or discard your draft before you close this window.",
            ));
            cx.notify();
            return false;
        }

        true
    }

    fn appearance(&self) -> (Theme, Terminal) {
        self.draft
            .as_ref()
            .map_or_else(Default::default, Draft::appearance)
    }

    const fn query(&self, field: Field) -> &Query {
        &self.fields[field.index()]
    }

    fn change(&mut self, edit: impl FnOnce(&mut Edits), cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft {
            edit(&mut draft.edits);
            self.notice = None;
            cx.notify();
        }
    }

    fn select_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        self.fields[Field::Search.index()] = Query::default();
        self.scroll.set_offset(gpui::Point::default());
        self.recording = None;
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self
            .field_focus
            .iter()
            .position(|focus| focus.is_focused(window))
            && self.fields[index].is_composing()
            && event.keystroke.key != "tab"
        {
            if event.keystroke.key == "escape" {
                self.fields[index].edit(Edit::Cancel);
                cx.notify();
            }
            cx.stop_propagation();
        } else if self.theme_flow.preview().is_some()
            && event.keystroke.key == "escape"
            && event.keystroke.modifiers == gpui::Modifiers::default()
        {
            self.cancel_theme(window, cx);
            cx.stop_propagation();
        } else if !self.theme_flow.active()
            && let Some(action) = self.recording
        {
            self.shortcut_key(action, event, window, cx);
        } else if event.keystroke.key == "tab"
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.function
        {
            if event.keystroke.modifiers.shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            cx.stop_propagation();
        }
    }

    fn command_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        if !is_primary(k) {
            return;
        }
        match k.key.as_str() {
            "f" if !self.theme_flow.active() => {
                self.field_focus[Field::Search.index()].focus(window, cx);
            }
            "s" if self.theme_flow.preview().is_some()
                || (!self.theme_flow.active() && self.dirty()) =>
            {
                self.save(cx);
            }
            "w" if self.can_close(cx) => window.remove_window(),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn open_config(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = open_config(cx) {
            self.notice = Some(Notice::Error(format!("Cannot open config.lua. {error:#}")));
            cx.notify();
        }
    }
}

const fn is_primary(k: &Keystroke) -> bool {
    (k.modifiers.control || k.modifiers.platform) && !k.modifiers.alt && !k.modifiers.shift
}

fn matches(query: &str, labels: &[&str]) -> bool {
    query.split_whitespace().all(|word| {
        labels
            .iter()
            .any(|label| label.to_lowercase().contains(word))
    })
}

#[cfg(all(test, feature = "visual-tests", debug_assertions))]
mod tests;
