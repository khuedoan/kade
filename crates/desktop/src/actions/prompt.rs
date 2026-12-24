use crate::actions::{
    Command, Page, Palette, PaletteItems, PendingAction, PromptSource, PromptState, ScriptPrompt,
};
use crate::query::Query;
use crate::window::Desktop;
use crate::{actions, window};
use gpui::{Context, Window};
use kade_config::{Argument, Config, Prompt};
use kade_protocol::api::client::prompt::{Choice, ClientPrompt, Pick, PromptAnswer};
use std::collections::{BTreeMap, BTreeSet};

impl Palette {
    pub(crate) fn action_prompt<'a>(&'a self, config: &'a Config) -> Option<&'a Prompt> {
        if let Some(script) = self.script_prompt() {
            return Some(&script.prompt);
        }

        self.local_prompt(config)
    }

    fn local_prompt<'a>(&self, config: &'a Config) -> Option<&'a Prompt> {
        let action = self.pending_action()?;
        config.prompts(&action.name).get(action.args.len())
    }

    fn for_prompt(source: PromptSource, config: &Config) -> Self {
        let mut palette = Self::new(Page::ActionPrompt(PromptState {
            source,
            checked: BTreeSet::new(),
        }));
        palette.reset_prompt(config);
        palette
    }

    fn reset_prompt(&mut self, config: &Config) {
        let Page::ActionPrompt(state) = &mut self.page else {
            return;
        };

        let prompt = match &state.source {
            PromptSource::Action(action) => &config.prompts(&action.name)[action.args.len()],
            PromptSource::Script(script) => &script.prompt,
        };

        self.query = Query::default();
        self.notice = None;
        self.selected = 0;
        self.target = None;
        state.checked.clear();

        match prompt {
            Prompt::Text {
                default: Some(text),
                ..
            } => {
                self.query = text.clone().into();
                self.query.select_all();
            }
            Prompt::Choice { pick, selected, .. } => {
                state.checked.extend(
                    pick.items
                        .iter()
                        .enumerate()
                        .filter_map(|(i, item)| item.selected().then_some(i)),
                );

                if let Some(value) = &pick.value {
                    self.query = value.clone().into();
                } else {
                    self.selected = *selected;
                }
            }
            _ => {}
        }

        self.scroll_to_selection();
    }

    fn choice_answer(
        query: &Query,
        checked: &BTreeSet<usize>,
        pick: &Pick,
        index: usize,
    ) -> Option<PromptAnswer> {
        if pick.multiple {
            let ids = checked
                .iter()
                .map(|&i| pick.items[i].id().to_owned())
                .collect();
            Some(PromptAnswer::Multiple(ids))
        } else if let Some(item) = pick.items.get(index) {
            Some(PromptAnswer::Text(item.id().to_owned()))
        } else if pick.allow_other && !query.as_str().trim().is_empty() {
            Some(PromptAnswer::Other {
                text: query.as_str().to_owned(),
            })
        } else {
            None
        }
    }

    pub(crate) fn prompt_items<'a>(&'a self, config: &'a Config, query: &str) -> PaletteItems<'a> {
        let Some(prompt) = self.action_prompt(config) else {
            return vec![];
        };

        match prompt {
            Prompt::Text {
                integer, confirm, ..
            } => vec![(
                Command::AnswerPrompt(0),
                confirm.as_deref().unwrap_or("Continue"),
                if *integer { "Integer" } else { "Enter" },
            )],
            Prompt::Choice { pick, .. } => {
                let mut items = pick
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| actions::matches_query(query, item.search_fields()))
                    .map(|(index, item)| (Command::AnswerPrompt(index), item.title(), ""))
                    .collect::<Vec<_>>();

                if pick.allow_other && !query.is_empty() {
                    items.push((
                        Command::AnswerPrompt(pick.items.len()),
                        self.query.as_str(),
                        "Use typed text",
                    ));
                }

                items
            }
            Prompt::Confirm(_)
                if self
                    .script_prompt()
                    .is_some_and(|p| p.after_consent.is_some()) =>
            {
                vec![
                    (Command::AnswerPrompt(0), "Cancel", "Esc"),
                    (Command::AnswerPrompt(1), "Enter a reply", ""),
                ]
            }
            Prompt::Confirm(_) if self.script_prompt().is_some() => vec![
                (Command::AnswerPrompt(0), "No", ""),
                (Command::AnswerPrompt(1), "Yes", ""),
            ],
            Prompt::Confirm(_) => vec![
                (Command::AnswerPrompt(0), "Cancel", "Esc"),
                (Command::AnswerPrompt(1), "Confirm", ""),
            ],
        }
    }

    fn answer(&mut self, config: &Config, index: usize) -> Answer {
        let Some(prompt) = self.local_prompt(config) else {
            return Answer::Cancel;
        };

        let (key, value) = match prompt {
            Prompt::Confirm(_) => {
                return if index == 1 {
                    Answer::Run
                } else {
                    Answer::Cancel
                };
            }
            Prompt::Choice { name, pick, .. } => {
                let Page::ActionPrompt(state) = &self.page else {
                    return Answer::Cancel;
                };

                let value = match Self::choice_answer(&self.query, &state.checked, pick, index) {
                    Some(PromptAnswer::Multiple(ids)) => Argument::Selection(ids),
                    Some(PromptAnswer::Text(text) | PromptAnswer::Other { text }) => {
                        Argument::Text(text)
                    }
                    _ => return Answer::Cancel,
                };

                (name, value)
            }
            Prompt::Text { name, integer, .. } => {
                let input = self.query.as_str();
                if *integer && input.parse::<i64>().is_err() {
                    self.notice = Some("Enter a signed 64-bit integer.".into());
                    return Answer::Retry;
                }

                (name, Argument::Text(input.to_owned()))
            }
        };

        let Page::ActionPrompt(PromptState {
            source: PromptSource::Action(action),
            ..
        }) = &mut self.page
        else {
            return Answer::Cancel;
        };

        action.args.insert(key.clone(), value);

        if self.local_prompt(config).is_some() {
            self.reset_prompt(config);
            Answer::Retry
        } else {
            Answer::Run
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Retry,
    Run,
    Cancel,
}

impl Desktop {
    pub(crate) fn script_prompt(
        &mut self,
        prompt: ClientPrompt,
        reply: async_channel::Sender<PromptAnswer>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.ui_has_keyboard()
                && self.input.keyboard.pending_paste.is_none()
                && self.input.keyboard.composition.is_none()
                && !self.workspace.undo_blocks_script_prompt(),
            "Desktop is busy"
        );

        let prompt = match prompt {
            ClientPrompt::Input { label } => Prompt::Text {
                name: String::new(),
                label,
                integer: false,
                default: None,
                placeholder: None,
                confirm: None,
            },
            ClientPrompt::Field(field) => Prompt::Text {
                name: String::new(),
                label: field.title,
                integer: false,
                default: field.value,
                placeholder: field.placeholder,
                confirm: field.confirm,
            },
            ClientPrompt::Confirm { label } => Prompt::Confirm(label),
            ClientPrompt::Choose { label, choices } => Prompt::Choice {
                name: String::new(),
                pick: Pick {
                    title: label,
                    items: choices.into_iter().map(Choice::Plain).collect(),
                    ..Default::default()
                }
                .into(),
                selected: 0,
            },
            ClientPrompt::Pick(pick) => Prompt::Choice {
                name: String::new(),
                pick: pick.into(),
                selected: 0,
            },
        };

        let (prompt, after_consent) = if matches!(&prompt, Prompt::Text { .. })
            || matches!(&prompt, Prompt::Choice { pick, .. } if pick.allow_other)
        {
            (Prompt::Confirm(prompt.label().to_owned()), Some(prompt))
        } else {
            (prompt, None)
        };

        self.input.shortcuts.clear();
        let source = PromptSource::Script(Box::new(ScriptPrompt {
            prompt,
            after_consent,
            reply: reply.clone(),
        }));
        self.overlay.open_palette(
            &mut self.workspace,
            &mut self.input,
            Palette::for_prompt(source, &self.settings.config),
        );
        cx.notify();

        let closed = async move {
            reply.closed().await;
            reply
        };
        Self::on_ready(cx, closed, |app, reply, cx| {
            if app
                .overlay
                .palette
                .as_ref()
                .and_then(Palette::script_prompt)
                .is_some_and(|script| script.reply.same_channel(&reply))
            {
                app.overlay
                    .dismiss_palette(&mut app.workspace, &mut app.input);
                cx.notify();
            }
        })
        .detach();

        Ok(())
    }

    pub(super) fn custom_action(&mut self, name: String, w: &Window, cx: &mut Context<Self>) {
        if self.settings.config.panel_width(&name).is_some() {
            self.sidebar.exit_focus_mode();
            self.panel.toggle_panel(&self.machines, name, cx);
            return;
        }

        let action = PendingAction {
            name,
            pane: self.workspace.focused_pane(),
            args: BTreeMap::new(),
        };

        if self.settings.config.prompts(&action.name).is_empty() {
            self.execute_action(action, w, cx);
        } else {
            self.overlay.open_palette(
                &mut self.workspace,
                &mut self.input,
                Palette::for_prompt(PromptSource::Action(action), &self.settings.config),
            );
        }
    }

    pub(super) fn answer_prompt(&mut self, index: usize, w: &Window, cx: &mut Context<Self>) {
        let Some(palette) = self.overlay.palette.as_mut() else {
            return;
        };

        let toggle = matches!(palette.action_prompt(&self.settings.config), Some(Prompt::Choice { pick, .. }) if pick.multiple && index < pick.items.len());
        let Page::ActionPrompt(state) = &mut palette.page else {
            return;
        };

        if toggle {
            if !state.checked.remove(&index) {
                state.checked.insert(index);
            }
            return;
        }

        if let PromptSource::Script(script) = &mut state.source {
            if let Some(next) = script.after_consent.take() {
                if index == 1 {
                    script.prompt = next;
                    palette.reset_prompt(&self.settings.config);
                } else {
                    self.overlay
                        .dismiss_palette(&mut self.workspace, &mut self.input);
                }
                return;
            }

            let answer = match &script.prompt {
                Prompt::Confirm(_) => Some(PromptAnswer::Confirm(index == 1)),
                Prompt::Choice { pick, .. } => {
                    Palette::choice_answer(&palette.query, &state.checked, pick, index)
                }
                Prompt::Text { .. } => Some(PromptAnswer::Text(palette.query.as_str().to_owned())),
            };
            if let Some(answer) = answer {
                window::reply_once(&script.reply, answer);
            }

            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
            return;
        }

        match palette.answer(&self.settings.config, index) {
            Answer::Retry => (),
            Answer::Cancel => self
                .overlay
                .dismiss_palette(&mut self.workspace, &mut self.input),
            Answer::Run => {
                let Some(Palette {
                    page:
                        Page::ActionPrompt(PromptState {
                            source: PromptSource::Action(action),
                            ..
                        }),
                    ..
                }) = self.overlay.accept_palette()
                else {
                    return;
                };

                if action.pane != self.workspace.focused_pane() {
                    self.feedback
                        .show("Action canceled because the focused pane changed.", cx);
                    return;
                }

                self.execute_action(action, w, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kade_config::{ActionContext, Effect};

    #[test]
    fn answers_validate_then_run_only_after_confirmation() -> anyhow::Result<()> {
        let config = Config::parse(
            r#"
            return {actions={demo={
                args={
                    count={type="integer"},
                    kind={type="string",choices={"short", "long"}},
                    text={type="string",default="sample",prompt="Enter text"},
                    use_color={type="boolean",default=false},
                },
                confirm="Send?",
                run=function(ctx)
                    local a = ctx.args
                    return {send = a.text .. (a.count + 1) .. a.kind .. (a.use_color and "color" or "")}
                end
            }}}
        "#,
        )?;

        let action = PendingAction {
            name: "demo".into(),
            pane: Some(crate::test_pane(1)),
            args: BTreeMap::new(),
        };
        let mut palette = Palette::for_prompt(PromptSource::Action(action), &config);

        palette.insert_query_text("invalid");
        assert_eq!(palette.answer(&config, 0), Answer::Retry);
        assert!(palette.notice.is_some());

        palette.query.select_all();
        palette.insert_query_text("9");
        assert_eq!(palette.answer(&config, 0), Answer::Retry);

        assert!(matches!(
            palette.prompt_items(&config, "lo")[0].0,
            Command::AnswerPrompt(1)
        ));
        assert_eq!(palette.answer(&config, 1), Answer::Retry);
        assert_eq!(palette.query.selected_text(), "sample");

        palette.insert_query_text("test");
        assert_eq!(palette.answer(&config, 0), Answer::Retry);

        assert_eq!(palette.answer(&config, 0), Answer::Cancel);
        assert_eq!(palette.answer(&config, 1), Answer::Run);

        let Page::ActionPrompt(PromptState {
            source: PromptSource::Action(action),
            ..
        }) = palette.page
        else {
            panic!("expected a local action")
        };

        assert_eq!(
            config.run_action(
                "demo",
                ActionContext {
                    pane: None,
                    host: None
                },
                action.args
            )?,
            Some(Effect::Send(b"test10long".to_vec()))
        );

        Ok(())
    }
}
