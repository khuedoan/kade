//! A failed SQLite delete must survive a host crash. Only the socket owner
//! reads this file, before it can consume any saved command.

use super::{Database, Error, Result, Store};
use crate::programs::{self, Restart};
use crate::shell::Startup;
use data_encoding::BASE64URL_NOPAD;
use kade_session::BlockId;
use portable_pty::CommandBuilder;
use rusqlite::{Connection, OptionalExtension as _, params};
use std::collections::BTreeMap;
use std::io::BufReader;
use std::path::{Path, PathBuf};

pub(super) struct Revocations {
    path: PathBuf,
    owners: BTreeMap<BlockId, Option<u32>>,
    dirty: bool,
}

impl Revocations {
    pub(super) fn open(root: &Path, socket: &[u8]) -> Result<Self> {
        use sha2::{Digest as _, Sha256};

        let id = BASE64URL_NOPAD.encode(&Sha256::digest(socket));
        let path = root.join(format!("revoked-{id}.json"));

        let owners = kade_paths::open_private(&path)?
            .map(|file| {
                serde_json::from_reader(BufReader::new(file))
                    .map_err(|source| Error::Journal(path.clone(), source))
            })
            .transpose()?
            .unwrap_or_default();

        Ok(Self {
            path,
            owners,
            dirty: false,
        })
    }

    pub(super) fn forget(&mut self, block: BlockId) -> Result<()> {
        if self.owners.remove(&block).is_some() {
            self.save()?;
        }
        Ok(())
    }

    fn save(&mut self) -> Result<()> {
        self.dirty = true;
        self.write()?;
        self.dirty = false;
        Ok(())
    }

    fn write(&self) -> Result<()> {
        if self.owners.is_empty() {
            kade_paths::remove_state_file(&self.path)?;
        } else {
            kade_paths::replace_private(&self.path, |file| {
                serde_json::to_writer(file, &self.owners)?;
                Ok(())
            })?;
        }
        Ok(())
    }
}

impl Store {
    fn delete(&self, db: &Connection, block: BlockId, pid: Option<u32>) -> Result<()> {
        db.execute(
            "DELETE FROM workspace_hints WHERE socket=?1 AND block_id=?2 AND (?3 IS NULL OR pid=?3)",
            params![self.socket.as_ref(), block.to_string(), pid],
        )
        .map_err(|source|Error::Delete(block,source))?;
        Ok(())
    }

    pub(crate) fn clear(&self, block: BlockId, pid: Option<u32>) -> Result<()> {
        let mut db = self.db();
        if let Err(error) = self.delete(&db.connection, block, pid) {
            db.revoked.owners.insert(block, pid);
            db.revoked.save()?;
            return Err(error);
        }

        db.revoked.forget(block)
    }

    pub(crate) fn retry_deletions(&self) -> Result<()> {
        self.retry(&mut self.db())
    }

    fn retry(&self, db: &mut Database) -> Result<()> {
        let Database {
            connection,
            revoked,
        } = db;

        let count = revoked.owners.len();
        let mut failure = None;
        revoked.owners.retain(|block, pid| {
            if let Err(error) = self.delete(connection, *block, *pid) {
                failure.get_or_insert(error);
                true
            } else {
                false
            }
        });

        if revoked.owners.len() != count || revoked.dirty {
            revoked.save()?;
        }

        failure.map_or(Ok(()), Err)
    }

    pub(crate) fn clear_finished_hints(&self) -> Result<()> {
        let db = &mut *self.db();
        let Database {
            connection,
            revoked,
        } = db;

        {
            let mut query = connection
                .prepare("SELECT block_id, pid, command FROM workspace_hints WHERE socket=?1")?;
            let mut rows = query.query([self.socket.as_ref()])?;

            while let Some(row) = rows.next()? {
                let pid = row.get(1)?;
                let command: String = row.get(2)?;
                if !serde_json::from_str::<Restart>(&command).is_ok_and(|hint| hint.active(pid)) {
                    let block = row.get::<_, String>(0)?.parse().map_err(Error::BlockId)?;
                    revoked.owners.insert(block, pid);
                    revoked.dirty = true;
                }
            }
        }

        self.retry(db)
    }
}

impl Store {
    pub(crate) fn retain_hints(&self, blocks: &[BlockId]) -> Result<()> {
        self.db().connection.execute(
            "DELETE FROM workspace_hints WHERE socket=?1 AND block_id NOT IN (SELECT value FROM json_each(?2))",
            params![self.socket.as_ref(), serde_json::to_string(blocks)?],
        )?;
        Ok(())
    }

    pub(crate) fn set_hint(&self, block: BlockId, pid: u32, command: &Restart) -> Result<()> {
        let command = serde_json::to_string(command)?;
        let mut db = self.db();
        db.connection.execute(
            "INSERT OR REPLACE INTO workspace_hints(socket, block_id, pid, command) VALUES (?,?,?,?)",
            params![self.socket.as_ref(), block.to_string(), pid, command],
        )?;

        db.revoked.forget(block)
    }

    pub(crate) fn take_command(
        &self,
        block: BlockId,
        startup: &Startup,
        fallback: impl FnOnce() -> Option<CommandBuilder>,
    ) -> Result<Option<CommandBuilder>> {
        let command: Option<String> = self
            .db()
            .connection
            .query_row(
                "DELETE FROM workspace_hints WHERE socket=?1 AND block_id=?2 RETURNING command",
                params![self.socket.as_ref(), block.to_string()],
                |row| row.get(0),
            )
            .optional()?;

        let Some(text) = command else {
            return Ok(fallback());
        };
        let restart = serde_json::from_str::<Restart>(&text)
            .map_err(programs::Error::from)
            .and_then(|hint| hint.command(startup));
        match restart {
            Ok(command) => Ok(Some(command)),
            Err(error) => {
                tracing::warn!(%block, reason = error.as_ref(), "Cannot restore the saved program. Opening a shell");
                Ok(None)
            }
        }
    }
}
