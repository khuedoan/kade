//! Match a service request to an installed provider before it enters the catalog.

use super::Service;
use super::external::Installed;
use super::filesystem::Filesystem;
use crate::admission::{Admission, Caller};
use crate::{Error, Result};
use kade_protocol::api::block::{BlockKind, BlockProvider, BlockUiKind, ServiceSpec};
use serde::Serialize;
use std::borrow::Cow;
use std::env;
use std::num::NonZeroU16;
use std::path::Path;

pub(crate) struct ProviderRegistry {
    builtins: &'static [BlockProvider<'static>],
    external: Installed,
}

pub(super) const BLOCK_PROVIDERS: &[BlockProvider<'static>] = &[
    BlockProvider {
        kind: BlockKind::Terminal,
        ui: Some(BlockUiKind::Terminal),
        methods: Cow::Borrowed(&["metadata"]),
        streams: &["screen"],
        name: None,
        method_schemas: None,
        event_schemas: None,
    },
    BlockProvider {
        kind: BlockKind::Filesystem,
        ui: None,
        methods: Cow::Borrowed(&["stat", "list"]),
        streams: &["read"],
        name: None,
        method_schemas: None,
        event_schemas: None,
    },
    BlockProvider {
        kind: BlockKind::DialTunnel,
        ui: None,
        methods: Cow::Borrowed(&["endpoint"]),
        streams: &["connect"],
        name: None,
        method_schemas: None,
        event_schemas: None,
    },
    BlockProvider {
        kind: BlockKind::ListenTunnel,
        ui: None,
        methods: Cow::Borrowed(&["endpoint"]),
        streams: &["accept"],
        name: None,
        method_schemas: None,
        event_schemas: None,
    },
];

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Discovered<'a> {
    BuiltIn(&'a BlockProvider<'static>),
    External(BlockProvider<'a>),
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self {
            builtins: BLOCK_PROVIDERS,
            external: Installed::default(),
        }
    }
}

impl ProviderRegistry {
    pub(crate) fn from_environment() -> Result<Self> {
        let Some(path) = env::var_os("KADE_PROVIDERS") else {
            return Ok(Self::default());
        };
        Ok(Self {
            external: Installed::load(Path::new(&path))?,
            ..Self::default()
        })
    }

    pub(crate) fn types<'a>(
        &'a self,
        access: &Admission,
    ) -> impl Iterator<Item = Discovered<'a>> + use<'a> {
        let builtins = self.builtins.iter().map(Discovered::BuiltIn);
        let local = matches!(access, Admission::Local);
        let external = self.external.types().filter(move |_| local);
        builtins.chain(external.map(Discovered::External))
    }

    pub(crate) fn acquire(
        &self,
        creator: Caller,
        request: ServiceSpec<Option<NonZeroU16>>,
    ) -> Result<Service> {
        Ok(match request {
            ServiceSpec::Filesystem { root } => {
                let filesystem = Filesystem::acquire(&root)?;
                Service::new(creator, ServiceSpec::Filesystem { root }, filesystem)
            }
            ServiceSpec::DialTunnel { port } => Service::dial(creator, port),
            ServiceSpec::ListenTunnel { port } => Service::listen(creator, port)?,
            ServiceSpec::External { name } => {
                if creator != Caller::Local {
                    return Err(Error::Conflict("This service is not authorized"));
                }
                let endpoint = self.external.acquire(&name)?;
                Service::new(creator, ServiceSpec::External { name }, endpoint)
            }
        })
    }

    pub(crate) fn wait_for_shutdown(&self) {
        self.external.wait_for_shutdown();
    }
}
