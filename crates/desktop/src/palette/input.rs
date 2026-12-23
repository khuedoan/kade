use super::Desktop;
use super::render::PickerRows;
use crate::actions::{Command, ConnectionEntry, Page, Palette};
use crate::components::query_field::{self, FieldOwner, FieldRef};
use crate::query::Edit;
use gpui::{App, Context, Keystroke, Modifiers, Window};
use kade_config::Prompt;
use kade_terminal::FindDirection;

#[derive(Clone, Copy, Eq, PartialEq)]
enum PickerAction {
    Accept,
    Earlier(usize),
    Later(usize),
}

impl FieldOwner for Desktop {
    type Field = ();

    fn field_ref(&self, (): ()) -> Option<FieldRef<'_>> {
        let palette = self.overlay.palette.as_ref()?;
        if !self.has_field_focus()
            || palette.connecting()
            || palette.scanning()
            || !palette.has_query()
            || matches!(
                palette.page,
                Page::TabActions { .. } | Page::SidebarActions { .. } | Page::SidebarOptions { .. }
            )
            || matches!(
                palette.action_prompt(&self.settings.config),
                Some(Prompt::Confirm(_))
            )
        {
            return None;
        }
        Some(FieldRef {
            query: &palette.query,
            focus: &self.focus,
            privacy: palette.privacy(),
        })
    }

    fn edit(&mut self, (): (), edit: Edit<'_>, cx: &mut Context<Self>) {
        if let Some(palette) = &mut self.overlay.palette
            && palette.edit_query(edit)
        {
            self.query_changed(cx);
        }
        cx.notify();
    }

    fn copy(&self, text: String, cx: &App) {
        self.workspace.view().write_clipboard(text, cx);
    }

    fn paste(&self, cx: &App) -> Option<String> {
        self.workspace.view().read_clipboard(cx)?.text()
    }
}

impl Desktop {
    pub(crate) fn find_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        if k.key == "escape" {
            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
        } else if cfg!(target_os = "macos") && k.modifiers.platform && k.key == "g" {
            let direction = if k.modifiers.shift {
                FindDirection::Older
            } else {
                FindDirection::Newer
            };
            self.step_find(Some(direction), cx);
        } else if k.key == "enter" && self.input.keyboard.copy_mode.is_some() {
            self.step_find(None, cx);
        } else if matches!(k.key.as_str(), "enter" | "up" | "down") {
            let direction = if k.key == "down" || k.modifiers.shift {
                FindDirection::Newer
            } else {
                FindDirection::Older
            };
            self.step_find(Some(direction), cx);
        } else {
            query_field::key(self, (), k, cx);
        }
        cx.notify();
    }

    fn query_changed(&mut self, cx: &mut Context<Self>) {
        let Some(palette) = self.overlay.palette.as_ref() else {
            return;
        };
        if matches!(palette.page, Page::SidebarFilter) {
            self.machines.set_sidebar_filter(palette.query.as_str(), cx);
        } else if let Page::FindText { pane, .. } = palette.page
            && let Some(terminal) = self.workspace.screen_mut(pane)
        {
            let query = palette.query.as_str();

            let result = if query.is_empty() {
                terminal.finish_find();
                if self.input.keyboard.copy_mode.is_some() {
                    Ok(())
                } else {
                    terminal.clear_selection().map(|_| ())
                }
            } else if self.input.keyboard.copy_mode.is_some() {
                terminal.prepare_copy_find(query)
            } else {
                terminal.find(query)
            };

            if let Err(error) = result {
                self.input.cancel_copy_find();
                self.feedback
                    .show(format!("Cannot search this pane. {error}"), cx);
            }
        }
    }
}
