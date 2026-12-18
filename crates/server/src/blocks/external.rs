//! Host-installed providers and the executable method contract.

mod process;

use super::provider::{CallContext, Provider, ServiceReply};
use super::registry::BLOCK_PROVIDERS;
use crate::events::ProviderEmission;
use crate::{Error, Result};
use kade_protocol::api::block::external::{
    ExternalEventSchemas, ExternalFields, ExternalMethods, ExternalName, ExternalType,
};
use kade_protocol::api::block::{BlockKind, BlockMethod, BlockProvider};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fs::{self, OpenOptions};
use std::io::Read as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

const VERSION: u8 = 1;
const MAX_FRAME: usize = 16 * 1024;
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_PROVIDERS: usize = 32;
const MAX_METHODS: usize = 16;
const MAX_EVENT_TYPES: usize = 16;
const MAX_EVENTS: usize = 8;
const MAX_FIELDS: usize = 16;
const MAX_CALLS: usize = 8;

#[derive(Default)]
pub(super) struct Installed {
    entries: BTreeMap<ExternalName, Arc<Definition>>,
    calls: Arc<Calls>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u8,
    providers: Vec<Definition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    name: ExternalName,
    executable: PathBuf,
    methods: ExternalMethods,
    events: Option<ExternalEventSchemas>,
}

pub(super) struct Executable {
    definition: Arc<Definition>,
    calls: Arc<Calls>,
}

#[derive(Serialize)]
struct Request<'a> {
    version: u8,
    method: &'a ExternalName,
    args: &'a ExternalFields,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u8,
    result: ExternalFields,
    #[serde(default)]
    events: Vec<ProviderEmission>,
}

#[derive(Serialize)]
#[serde(transparent)]
pub(crate) struct ExternalReply {
    result: ExternalFields,
    #[serde(skip)]
    pub(crate) provider: ExternalName,
    #[serde(skip)]
    pub(crate) events: Vec<ProviderEmission>,
}

impl Installed {
    pub(super) fn load(path: &Path) -> Result<Self> {
        if !path.is_absolute() {
            return Err(Error::Invalid("absolute KADE_PROVIDERS manifest path"));
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)?;
        if !file.metadata()?.is_file() {
            return Err(Error::Invalid("provider manifest file"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_MANIFEST + 1).read_to_end(&mut bytes)?;
        if u64::try_from(bytes.len())? > MAX_MANIFEST {
            return Err(Error::Limit("Provider manifest size"));
        }

        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        if manifest.version != VERSION {
            return Err(Error::Invalid("provider manifest version"));
        }
        if manifest.providers.len() > MAX_PROVIDERS {
            return Err(Error::Limit("Installed provider"));
        }

        let mut registry = Self::default();
        for mut definition in manifest.providers {
            definition.validate()?;
            let Entry::Vacant(slot) = registry.entries.entry(definition.name.clone()) else {
                return Err(Error::Invalid("duplicate provider name"));
            };
            slot.insert(Arc::new(definition));
        }
        Ok(registry)
    }

    pub(super) fn acquire(&self, name: &ExternalName) -> Result<Executable> {
        let definition = self
            .entries
            .get(name)
            .ok_or(Error::Missing("installed provider"))?;
        Ok(Executable {
            definition: Arc::clone(definition),
            calls: Arc::clone(&self.calls),
        })
    }

    pub(super) fn types(&self) -> impl Iterator<Item = BlockProvider<'_>> {
        self.entries.values().map(|definition| BlockProvider {
            kind: BlockKind::External,
            ui: None,
            methods: Cow::Owned(
                definition
                    .methods
                    .keys()
                    .map(ExternalName::as_str)
                    .collect(),
            ),
            streams: &[],
            name: Some(&definition.name),
            method_schemas: Some(&definition.methods),
            event_schemas: definition.events.as_ref(),
        })
    }

    pub(super) fn wait_for_shutdown(&self) {
        let mut state = self.calls.state.lock().expect("provider calls");
        state.closing = true;
        state = self
            .calls
            .idle
            .wait_while(state, |state| state.active > 0)
            .expect("provider calls");
        drop(state);
    }
}

impl Definition {
    fn validate(&mut self) -> Result<()> {
        let name = self.name.as_str();
        if BLOCK_PROVIDERS
            .iter()
            .any(|provider| provider.kind.name() == name)
        {
            return Err(Error::Invalid("reserved provider name"));
        }
        if self.methods.is_empty()
            || self.methods.len() > MAX_METHODS
            || self
                .methods
                .values()
                .any(|method| method.args.len() > MAX_FIELDS || method.result.len() > MAX_FIELDS)
        {
            return Err(Error::Invalid("provider method or field count"));
        }
        if self.events.as_ref().is_some_and(|events| {
            events.len() > MAX_EVENT_TYPES
                || events.values().any(|fields| fields.len() > MAX_FIELDS)
        }) {
            return Err(Error::Invalid("provider event or field count"));
        }
        if !self.executable.is_absolute() {
            return Err(Error::Invalid("absolute provider executable path"));
        }
        let executable = fs::canonicalize(&self.executable)?;
        let metadata = executable.metadata()?;
        if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
            return Err(Error::Invalid("provider executable file"));
        }
        self.executable = executable;
        Ok(())
    }
}

impl Provider for Executable {
    fn call(&self, request: BlockMethod, context: &CallContext<'_>) -> Result<ServiceReply> {
        let BlockMethod::External { name, args } = request else {
            return Err(Error::Invalid("block method for provider"));
        };
        let method = self
            .definition
            .methods
            .get(&name)
            .ok_or(Error::Missing("provider method"))?;
        if !matches_schema(&args, &method.args) {
            return Err(Error::Invalid("provider method arguments"));
        }
        let input = serde_json::to_vec(&Request {
            version: VERSION,
            method: &name,
            args: &args,
        })?;
        if input.len() > MAX_FRAME {
            return Err(Error::Limit("Provider request size"));
        }
        let _permit = self.calls.enter()?;
        let output = process::run(&self.definition.executable, &input, context)?;
        let reply: Reply =
            serde_json::from_slice(&output).map_err(|_| Error::Invalid("provider reply format"))?;
        if reply.version != VERSION || !matches_schema(&reply.result, &method.result) {
            return Err(Error::Invalid("provider reply version or fields"));
        }
        if reply.events.len() > MAX_EVENTS
            || reply.events.iter().any(|event| {
                self.definition
                    .events
                    .as_ref()
                    .and_then(|events| events.get(&event.name))
                    .is_none_or(|schema| !matches_schema(&event.payload, schema))
            })
        {
            return Err(Error::Invalid("provider reply events"));
        }
        Ok(ServiceReply::External(ExternalReply {
            result: reply.result,
            provider: self.definition.name.clone(),
            events: reply.events,
        }))
    }
}

fn matches_schema(values: &ExternalFields, schema: &BTreeMap<ExternalName, ExternalType>) -> bool {
    values.len() == schema.len()
        && values
            .iter()
            .all(|(name, value)| schema.get(name) == Some(&value.field_type()))
}

#[derive(Default)]
struct Calls {
    state: Mutex<CallState>,
    idle: Condvar,
}

#[derive(Default)]
struct CallState {
    active: usize,
    closing: bool,
}

struct Permit<'a>(&'a Calls);

impl Calls {
    fn enter(&self) -> Result<Permit<'_>> {
        let mut state = self.state.lock().expect("provider calls");
        if state.closing {
            return Err(Error::Stopping);
        }
        if state.active >= MAX_CALLS {
            return Err(Error::Limit("Concurrent provider call"));
        }
        state.active += 1;
        drop(state);
        Ok(Permit(self))
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().expect("provider calls");
        state.active -= 1;
        if state.active == 0 {
            self.0.idle.notify_all();
        }
    }
}
