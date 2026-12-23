use crate::actions::{
    Command, Page, Palette, PaletteItems, PendingAction, PromptSource, PromptState, ScriptPrompt,
};
use kade_config::{Argument, Config, Prompt};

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
}

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Retry,
    Run,
    Cancel,
}
