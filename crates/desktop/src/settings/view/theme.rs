use super::super::theme::{NamedTheme, ThemeName};
use super::{Notice, SettingsView};
use anyhow::{Context as _, Result};
use gpui::{AppContext as _, Context, PathPromptOptions, Window};
use kade_config::Terminal;
use kade_config::theme::Theme;

pub(super) enum Flow {
    Idle,
    Choosing,
    Preview {
        theme: NamedTheme,
        error: Option<String>,
    },
}

impl Flow {
    pub(super) const fn active(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    pub(super) const fn preview(&self) -> Option<&NamedTheme> {
        match self {
            Self::Preview { theme, .. } => Some(theme),
            Self::Idle | Self::Choosing => None,
        }
    }
}

impl SettingsView {
    pub(super) fn choose_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.theme_flow.active() {
            return;
        }
        let appearance = self.appearance;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import theme".into()),
        });
        self.theme_flow = Flow::Choosing;
        self.recorder_focus.focus(window, cx);
        cx.notify();

        cx.spawn(async move |view, cx| {
            let result = async {
                let Some(paths) = picked.await.context("Cannot open the file picker")?? else {
                    return Ok(None);
                };
                let [path] = paths.as_slice() else {
                    anyhow::bail!("Choose one theme file.");
                };
                let path = path.clone();
                let theme = cx.background_spawn(async move { NamedTheme::read(&path, appearance) });
                theme.await.map(Some)
            }
            .await;
            drop(view.update(cx, |view, cx| view.finish_import(result, cx)));
        })
        .detach();
    }

    fn finish_import(&mut self, result: Result<Option<NamedTheme>>, cx: &mut Context<Self>) {
        self.theme_flow = Flow::Idle;
        let result = result.and_then(|theme| {
            let Some(theme) = theme else { return Ok(()) };
            let Some(draft) = &self.draft else {
                return Ok(());
            };
            draft.edits.check_theme(&theme)?;
            self.theme_flow = Flow::Preview { theme, error: None };
            Ok(())
        });
        if let Err(error) = result {
            self.notice = Some(Notice::Error(format!("Cannot import theme. {error:#}")));
        }
        cx.notify();
    }

    pub(super) fn choose_saved_theme(
        &mut self,
        name: &ThemeName,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(palette) = self
            .draft
            .as_ref()
            .and_then(|draft| draft.edits.themes().get(name))
        {
            let theme = NamedTheme {
                name: name.clone(),
                palette: palette.clone(),
            };
            self.theme_flow = Flow::Preview { theme, error: None };
            self.recorder_focus.focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn cancel_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.theme_flow = Flow::Idle;
        self.recorder_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn preview_appearance(&self) -> (Theme, Terminal) {
        let (mut theme, terminal) = self.appearance();
        if let Some(preview) = self.theme_flow.preview() {
            preview.preview(&mut theme.scheme_mut(self.appearance).terminal);
        }
        (theme, terminal)
    }
}
