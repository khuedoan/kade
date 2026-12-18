use super::Destination;
use super::client::DesktopTarget;
use anyhow::{Context as _, Result, bail, ensure};
use clap::Args;
use clap::builder::NonEmptyStringValueParser;
use kade_config::{ActionContext, Argument, Config, Effect, Prompt};
use kade_protocol::api::block::BlockEvent;
use kade_protocol::api::request::{ApiRequest, BlockRequest, ClientRequest};
use std::collections::BTreeMap;
use std::env;

#[derive(Args)]
pub(crate) struct Action {
    name: String,
    /// Target block. Defaults to the current Kade terminal.
    #[arg(long, value_parser = NonEmptyStringValueParser::new())]
    block: Option<String>,
    #[command(flatten)]
    destination: DesktopTarget,
    #[arg(value_name = "KEY=VALUE", value_parser = argument)]
    arguments: Vec<(String, String)>,
}

fn argument(text: &str) -> Result<(String, String)> {
    let (key, value) = text.split_once('=').context("Expected KEY=VALUE")?;
    Ok((key.to_owned(), value.to_owned()))
}

impl Action {
    pub(super) fn command(self, host: &Destination) -> Result<Option<ApiRequest>> {
        let name = self.name.as_str();
        let client = self.destination.client;
        let mut args = BTreeMap::new();
        for (key, value) in self.arguments {
            ensure!(
                args.insert(key.clone(), Argument::Text(value)).is_none(),
                "Repeated argument {key:?}"
            );
        }
        let handle = host
            .uses_local_context()
            .then(|| env::var("KADE_TERMINAL").ok().filter(|s| !s.is_empty()))
            .flatten();
        let path = kade_paths::config()?.join("config.lua");
        let config = Config::load_for_host(&path)?
            .with_context(|| format!("Cannot open {}", path.display()))?;

        for prompt in config.prompts(name) {
            if let Prompt::Choice { name, pick, .. } = prompt
                && pick.multiple
                && let Some(arg) = args.get_mut(name)
                && let Argument::Text(text) = arg
            {
                *arg = Argument::Selection(serde_json::from_str(text).with_context(|| {
                    format!("Expected a JSON array of choice IDs for {name:?}")
                })?);
            }
        }

        let context = ActionContext {
            pane: self.block.as_deref().or(handle.as_deref()),
            host: None,
        };

        match config.run_action(name, context, args)? {
            Some(Effect::Send(_)) if client.is_some() => {
                bail!("Use --client only for desktop commands")
            }
            Some(Effect::Send(bytes)) => Ok(Some(ApiRequest::Block(BlockRequest::Event {
                process: super::stream::terminal(
                    host,
                    &match self.block {
                        Some(reference) => reference,
                        None => host
                            .current_block()?
                            .context(
                                "Specify --block BLOCK to send input outside a hosted terminal",
                            )?
                            .to_string(),
                    },
                )?,
                event: BlockEvent::Text(
                    String::from_utf8(bytes).context("The CLI requires UTF-8 input")?,
                ),
            }))),
            Some(Effect::Command(name)) if client.is_some() => {
                Ok(Some(ApiRequest::Client(ClientRequest::Action {
                    client,
                    request: super::client::desktop_command(&name)?,
                })))
            }
            Some(Effect::Command(command)) => {
                bail!("Action {name:?} requires Kade desktop to run {command:?}")
            }
            None => Ok(None),
        }
    }
}
