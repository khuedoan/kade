//! Keep the workspace and its single-use restart hints separate for each socket.

pub(crate) mod checkpoints;
mod revocations;

mod error;
pub(crate) use error::{Error, Result};

use self::revocations::Revocations;
use rusqlite::{Connection, OptionalExtension as _, params};
use rustix::process;
use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::Duration;

fn try_lock<T>(lock: &Mutex<T>) -> Result<MutexGuard<'_, T>> {
    match lock.try_lock() {
        Ok(guard) => Ok(guard),
        Err(TryLockError::WouldBlock) => Err(Error::Busy),
        Err(TryLockError::Poisoned(error)) => panic!("workspace storage: {error}"),
    }
}

#[derive(Clone)]
pub(crate) struct Store {
    db: Arc<Mutex<Database>>,
    socket: Arc<[u8]>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct WorkspaceRecord {
    pub(crate) layout: String,
    pub(crate) tunnels: Option<String>,
}

struct Database {
    connection: Connection,
    revoked: Revocations,
}

impl Store {
    pub(crate) fn open(socket: &Path) -> Result<Option<Self>> {
        if process::getuid().is_root()
            || process::getuid() != process::geteuid()
            || process::getgid() != process::getegid()
        {
            return Ok(None);
        }
        if env::var_os("KADE_RESUME").is_some_and(|value| value == "0") {
            return Ok(None);
        }

        let root = kade_paths::state()?;
        kade_paths::private_directory(&root)?;

        let path = root.join("resume.sqlite3");
        let _file = kade_paths::create_private(&path)?;

        let key = socket.as_os_str().as_encoded_bytes();
        let store = Self::initialize(Connection::open(path)?, &root, key)?;
        store.retry_deletions()?;

        Ok(Some(store))
    }

    fn initialize(connection: Connection, root: &Path, key: &[u8]) -> Result<Self> {
        connection.execute(
            "CREATE TABLE IF NOT EXISTS workspace_hints (
                socket BLOB NOT NULL, block_id TEXT NOT NULL, pid INTEGER, command TEXT NOT NULL,
                PRIMARY KEY(socket, block_id)
             )",
            [],
        )?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS workspaces (socket BLOB PRIMARY KEY, snapshot TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS workspace_tunnels (socket BLOB PRIMARY KEY, snapshot TEXT NOT NULL);",
        )?;
        let db = Database {
            connection,
            revoked: Revocations::open(root, key)?,
        };

        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            socket: Arc::from(key),
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test(connection: Connection, root: &Path) -> Result<Self> {
        Self::initialize(connection, root, b"test workspace")
    }

    fn db(&self) -> MutexGuard<'_, Database> {
        self.db.lock().expect("resume database mutex")
    }

    pub(crate) fn load_workspace(&self) -> Result<Option<WorkspaceRecord>> {
        Ok(self
            .db()
            .connection
            .query_row(
                "SELECT w.snapshot, t.snapshot FROM workspaces w
                 LEFT JOIN workspace_tunnels t USING (socket) WHERE w.socket=?1",
                [self.socket.as_ref()],
                |row| {
                    Ok(WorkspaceRecord {
                        layout: row.get(0)?,
                        tunnels: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    pub(crate) fn save_workspace(&self, record: &WorkspaceRecord) -> Result<()> {
        self.write_workspace(&mut self.db().connection, record)
    }

    fn try_save_workspace(&self, record: &WorkspaceRecord) -> Result<()> {
        let mut db = try_lock(&self.db)?;
        let connection = &mut db.connection;
        let timeout: u32 = connection.query_row("PRAGMA busy_timeout", [], |row| row.get(0))?;
        connection.busy_timeout(Duration::ZERO)?;
        let saved = self.write_workspace(connection, record);
        connection.busy_timeout(Duration::from_millis(u64::from(timeout)))?;
        drop(db);
        saved
    }

    fn write_workspace(&self, connection: &mut Connection, record: &WorkspaceRecord) -> Result<()> {
        let transaction = connection.transaction()?;
        let socket = self.socket.as_ref();
        transaction.execute(
            "INSERT INTO workspaces (socket, snapshot) VALUES (?1, ?2)
             ON CONFLICT(socket) DO UPDATE SET snapshot = excluded.snapshot",
            params![socket, record.layout],
        )?;
        if let Some(tunnels) = &record.tunnels {
            transaction.execute(
                "INSERT INTO workspace_tunnels (socket, snapshot) VALUES (?1, ?2)
                 ON CONFLICT(socket) DO UPDATE SET snapshot = excluded.snapshot",
                params![socket, tunnels],
            )?;
        } else {
            transaction.execute("DELETE FROM workspace_tunnels WHERE socket=?1", [socket])?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn save_directories(&self, changes: &[(usize, PathBuf)]) -> Result<()> {
        let changes = changes
            .iter()
            .map(|(index, cwd)| Ok((*index, cwd.to_str().ok_or(Error::Directory)?)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let changes = serde_json::to_string(&changes)?;
        self.db().connection.execute(
            "UPDATE workspaces SET snapshot=json_set(snapshot, '$.shells', json((
                 SELECT json_group_array(json(record)) FROM (
                     SELECT CASE WHEN change.value IS NULL THEN shell.value
                                 ELSE json_set(shell.value, '$.cwd', change.value) END AS record
                     FROM json_each(workspaces.snapshot, '$.shells') AS shell
                     LEFT JOIN json_each(?1) AS change ON change.key=CAST(shell.key AS TEXT)
                     ORDER BY shell.key
                 )
             ))) WHERE socket=?2",
            params![changes, self.socket.as_ref()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, Store, WorkspaceRecord};
    use anyhow::Result;
    use kade_session::BlockId;
    use rusqlite::Connection;
    use std::num::NonZeroU128;

    #[test]
    fn revocation_retains_the_block_and_database_error_until_retry() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::initialize(Connection::open_in_memory()?, root.path(), b"one")?;
        let block = BlockId(NonZeroU128::MIN);
        {
            let db = store.db();
            db.connection.execute(
                "INSERT INTO workspace_hints(socket,block_id,pid,command) VALUES (?1,?2,7,'{}')",
                (b"one".as_slice(), block.to_string()),
            )?;
            db.connection.execute_batch(
                "CREATE TRIGGER fail BEFORE DELETE ON workspace_hints BEGIN SELECT RAISE(ABORT,'denied'); END;"
            )?;
        }
        for result in [store.clear(block, Some(7)), store.retry_deletions()] {
            assert!(
                matches!(result, Err(Error::Delete(id,rusqlite::Error::SqliteFailure(..))) if id==block)
            );
        }
        store.db().connection.execute_batch("DROP TRIGGER fail")?;
        store.retry_deletions()?;
        let count: i64 =
            store
                .db()
                .connection
                .query_row("SELECT count(*) FROM workspace_hints", [], |row| row.get(0))?;
        assert_eq!(count, 0);
        assert_eq!(root.path().read_dir()?.count(), 0);
        Ok(())
    }

    #[test]
    fn a_tunnel_write_failure_keeps_the_previous_layout_and_listeners() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = Store::for_test(Connection::open_in_memory()?, root.path())?;
        let original = WorkspaceRecord {
            layout: "before".into(),
            tunnels: Some("listener".into()),
        };
        store.save_workspace(&original)?;
        store.db().connection.execute_batch(
            "CREATE TRIGGER refuse_tunnels BEFORE UPDATE ON workspace_tunnels
             BEGIN SELECT RAISE(ABORT, 'failed second write'); END",
        )?;
        let mut change = WorkspaceRecord {
            layout: "after".into(),
            tunnels: Some("new listener".into()),
        };
        assert!(matches!(
            store.save_workspace(&change),
            Err(Error::Database(_))
        ));
        assert_eq!(store.load_workspace()?, Some(original));

        change.tunnels = None;
        store.save_workspace(&change)?;
        assert_eq!(store.load_workspace()?, Some(change));
        Ok(())
    }

    #[test]
    fn directory_scan_updates_all_paths_in_one_statement() -> Result<()> {
        use kade_protocol::api::window::MAX_HOSTED_TERMINALS;
        use serde_json::{Value, json};
        use std::path::PathBuf;

        let root = tempfile::tempdir()?;
        let store = Store::initialize(
            Connection::open(root.path().join("test.sqlite3"))?,
            root.path(),
            b"test",
        )?;

        let names: Vec<_> = (0..MAX_HOSTED_TERMINALS)
            .rev()
            .map(|i| format!("shell-{i}"))
            .collect();
        let shells: Vec<_> = names
            .iter()
            .map(|name| json!({"name": name, "cwd": null}))
            .collect();
        let workspace = WorkspaceRecord {
            layout: json!({"shells": shells, "windows": []}).to_string(),
            tunnels: Some("listener".into()),
        };
        store.save_workspace(&workspace)?;

        let changes: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(index, name)| (index, PathBuf::from(format!("/project '{name}'"))))
            .collect();
        store.db().connection.execute_batch(
            "CREATE TRIGGER refuse_last_directory BEFORE UPDATE ON workspaces
             WHEN json_extract(NEW.snapshot, '$.shells[#-1].cwd') IS NOT NULL
             BEGIN SELECT RAISE(ABORT, 'failed late in scan'); END",
        )?;

        let refused = store.save_directories(&changes);
        assert!(matches!(refused, Err(Error::Database(_))), "{refused:?}");
        assert_eq!(store.load_workspace()?.as_ref(), Some(&workspace));

        store
            .db()
            .connection
            .execute_batch("DROP TRIGGER refuse_last_directory")?;

        let before = store.db().connection.total_changes();
        store.save_directories(&changes)?;
        let updates = store.db().connection.total_changes() - before;
        assert_eq!(updates, 1);

        let record = store.load_workspace()?.expect("saved workspace");
        assert_eq!(record.tunnels, workspace.tunnels);
        let saved: Value = serde_json::from_str(&record.layout)?;
        for (index, name) in names.iter().enumerate() {
            assert_eq!(saved["shells"][index]["name"], *name);
            assert_eq!(saved["shells"][index]["cwd"], format!("/project '{name}'"));
        }

        Ok(())
    }
}
