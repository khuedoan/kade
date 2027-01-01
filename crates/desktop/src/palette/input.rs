use super::Desktop;
use super::render::PickerRows;
use crate::actions::{Command, ConnectionEntry, Page, Palette};
use crate::blocks::preview::PreviewRequest;
use crate::components::query_field::{self, FieldOwner, FieldRef};
use crate::hosts::pairing;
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

impl Palette {
    fn picker_action(&self, key: &Keystroke, w: &Window) -> Option<PickerAction> {
        let search = matches!(
            self.page,
            Page::Commands(_)
                | Page::Sessions(_)
                | Page::ManageSessions(_)
                | Page::TabSession(_)
                | Page::Tabs { .. }
                | Page::Panes { .. }
                | Page::Activity
        );
        let page = || PickerRows::new(self, None).page_size(w);
        match key.key.as_str() {
            "enter" => Some(PickerAction::Accept),
            "up" => Some(PickerAction::Earlier(1)),
            "down" => Some(PickerAction::Later(1)),
            "j" if search && key.modifiers == Modifiers::control() => Some(PickerAction::Later(1)),
            "k" if search && key.modifiers == Modifiers::control() => {
                Some(PickerAction::Earlier(1))
            }
            "pageup" if search && key.modifiers == Modifiers::default() => {
                Some(PickerAction::Earlier(page()))
            }
            "pagedown" if search && key.modifiers == Modifiers::default() => {
                Some(PickerAction::Later(page()))
            }
            _ => None,
        }
    }

    fn camera_key(&self, k: &Keystroke) -> bool {
        matches!(self.page, Page::Connect(ConnectionEntry::Invite))
            && ((k.key == "r" && (k.modifiers.control || k.modifiers.platform))
                || (k.key == "escape" && self.scanning()))
    }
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
    pub(crate) fn palette_key(&mut self, k: &Keystroke, w: &Window, cx: &mut Context<Self>) {
        let Some(palette) = self.overlay.palette.as_ref() else {
            return;
        };

        let key = k.key.as_str();
        let preview = key == "space"
            && k.modifiers == Modifiers::default()
            && matches!(palette.page, Page::FileLinks(_));
        let filter = matches!(palette.page, Page::SidebarFilter);
        let toggle = key == "space"
            && k.modifiers == Modifiers::default()
            && matches!(palette.page, Page::SidebarOptions { .. });
        let action = if preview || toggle {
            Some(PickerAction::Accept)
        } else {
            palette.picker_action(k, w)
        };

        if palette.camera_key(k) {
            self.overlay.toggle_camera(&self.workspace, cx);
        } else if key == "escape" || (filter && key == "enter") {
            if filter && key == "escape" {
                self.machines.set_sidebar_filter("", cx);
            }
            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
        } else if palette.answering() {
            let palette = self.overlay.palette.as_mut().expect("open SSH prompt");
            if key == "enter" {
                palette.answer_ssh();
            } else {
                query_field::key(self, (), k, cx);
            }
        } else if palette.connecting() || (palette.scanning() && key != "tab") {
            return;
        } else if key == "tab" {
            pairing::switch_tab(self, cx);
        } else if key == "enter"
            && let Some(message) = palette
                .connection_error()
                .or_else(|| self.machines.access.refusal(&palette.destination()?))
        {
            self.overlay.palette.as_mut().expect("open field").notice = Some(message.into());
        } else if key == "enter"
            && (k.modifiers.control || k.modifiers.platform)
            && let Some(Prompt::Choice { pick, .. }) = palette.action_prompt(&self.settings.config)
            && pick.multiple
        {
            self.run(&Command::AnswerPrompt(pick.items.len()), w, cx);
            return;
        } else if let Some(action) = action {
            let items = self.palette_items(palette, w, cx);
            if preview && items.is_empty() {
                query_field::key(self, (), k, cx);
                return;
            }

            let last = items.len().saturating_sub(1);
            let index = match (palette.selected_row(&items), action) {
                (Some(selected), PickerAction::Earlier(n)) => selected.saturating_sub(n),
                (Some(selected), PickerAction::Later(n)) => (selected + n).min(last),
                (Some(selected), PickerAction::Accept) => selected,
                (None, PickerAction::Accept) => return,
                (None, _) => palette.selected.min(last),
            };
            let command = items.get(index).map(|item| item.0.clone());

            if preview && let Some(Command::PreviewHostFile(path)) = command {
                self.preview_files(
                    self.workspace.focused_pane(),
                    PreviewRequest::QuickPath(path),
                    cx,
                );
            } else if action == PickerAction::Accept {
                if let Some(command) = command {
                    let command = if toggle {
                        command.sidebar_toggle()
                    } else {
                        command
                    };
                    self.run(&command, w, cx);
                }
            } else {
                self.overlay
                    .palette
                    .as_mut()
                    .expect("open picker")
                    .select(index, command);
            }
        } else {
            query_field::key(self, (), k, cx);
        }

        cx.notify();
    }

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
