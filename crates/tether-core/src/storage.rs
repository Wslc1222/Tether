use crate::{
    AccessMode, Session, SessionEvent, SessionOrigin, SessionStatus, SessionUsage, Workspace,
};
use rusqlite::{params, types::Type, Connection, OptionalExtension, Row};
use serde::de::{value::StrDeserializer, DeserializeOwned};
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use thiserror::Error;

#[cfg(test)]
mod tests;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("无法确定 Tether 数据目录")]
    NoDataDirectory,
    #[error("无法访问 Tether 数据目录: {0}")]
    Io(#[from] std::io::Error),
    #[error("SQLite 操作失败: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("会话数据编码失败: {0}")]
    Json(#[from] serde_json::Error),
    #[error("工作区路径不是有效的 UTF-8: {0:?}")]
    InvalidPath(PathBuf),
}

/// 只存储通过 Tether 管理的工作区、会话和事件。
pub struct SqliteStore {
    db: Connection,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workspaces (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    path TEXT NOT NULL UNIQUE,
    access_mode TEXT NOT NULL,
    default_runner TEXT
);
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    runner_id TEXT NOT NULL,
    origin TEXT NOT NULL,
    status TEXT NOT NULL,
    external_session_id TEXT,
    model TEXT,
    thinking_level TEXT,
    unread INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    usage_json TEXT
);
CREATE INDEX IF NOT EXISTS sessions_updated ON sessions(updated_at_ms DESC, id);
CREATE INDEX IF NOT EXISTS sessions_workspace_updated
    ON sessions(workspace_id, updated_at_ms DESC, id);

CREATE TABLE IF NOT EXISTS session_events (
    sequence INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    request_id TEXT,
    timestamp_ms INTEGER NOT NULL,
    kind TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS session_events_request ON session_events(session_id, request_id, sequence);
CREATE INDEX IF NOT EXISTS session_events_order ON session_events(session_id, sequence);
";

const WORKSPACE_COLUMNS: &str = "id, name, path, access_mode, default_runner";
const SESSION_COLUMNS: &str = "id, title, workspace_id, runner_id, origin, status,
    external_session_id, model, thinking_level, unread, created_at_ms, updated_at_ms";

// SQLite 的 trim 默认只去掉空格。指定 Unicode 空白字符以对齐 Rust 的 str::trim。
const HAS_BRAIN_PROMPT: &str = "EXISTS(
    SELECT 1 FROM session_events e
    WHERE e.session_id = sessions.id
      AND json_extract(e.kind, '$.type') = 'prompt'
      AND COALESCE(json_extract(e.kind, '$.sender'), '') NOT GLOB 'plugin:*'
      AND lower(trim(COALESCE(json_extract(e.kind, '$.sender'), ''),
          char(9, 10, 11, 12, 13, 32, 133, 160, 5760, 8192, 8193, 8194, 8195, 8196,
               8197, 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288)))
          NOT IN ('', '你', '本地', 'local', 'user')
)";

impl SqliteStore {
    /// 默认使用 `$XDG_DATA_HOME/tether/tether.db` 或 `~/.local/share/tether/tether.db`。
    pub fn open_default() -> Result<Self, StoreError> {
        let data_dir = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::home_dir().map(|home| home.join(".local/share")))
            .ok_or(StoreError::NoDataDirectory)?;
        Self::open(data_dir.join("tether/tether.db"))
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let path = path.as_ref();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        Self::initialize(db)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::initialize(Connection::open_in_memory()?)
    }

    fn initialize(db: Connection) -> Result<Self, StoreError> {
        db.pragma_update(None, "foreign_keys", true)?;
        db.execute_batch(SCHEMA)?;
        let transaction = db.unchecked_transaction()?;
        let has_usage: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name = 'usage_json')",
            [],
            |row| row.get(0),
        )?;
        if !has_usage {
            transaction.execute("ALTER TABLE sessions ADD COLUMN usage_json TEXT", [])?;
        }
        transaction.commit()?;

        Ok(Self { db })
    }

    pub fn create_workspace(&self, workspace: &Workspace) -> Result<(), StoreError> {
        self.db.execute(
            &format!("INSERT INTO workspaces ({WORKSPACE_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5)"),
            params![
                workspace.id,
                workspace.name,
                path_text(&workspace.path)?,
                access_mode_text(workspace.access_mode),
                workspace.default_runner,
            ],
        )?;
        Ok(())
    }

    pub fn update_workspace(&self, workspace: &Workspace) -> Result<bool, StoreError> {
        Ok(self.db.execute(
            "UPDATE workspaces SET name = ?2, path = ?3, access_mode = ?4, default_runner = ?5
             WHERE id = ?1",
            params![
                workspace.id,
                workspace.name,
                path_text(&workspace.path)?,
                access_mode_text(workspace.access_mode),
                workspace.default_runner,
            ],
        )? != 0)
    }

    /// 删除工作区及其会话和事件。
    pub fn remove_workspace(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self
            .db
            .execute("DELETE FROM workspaces WHERE id = ?1", [id])?
            != 0)
    }

    pub fn get_workspace(&self, id: &str) -> Result<Option<Workspace>, StoreError> {
        Ok(self
            .db
            .query_row(
                &format!("SELECT {WORKSPACE_COLUMNS} FROM workspaces WHERE id = ?1"),
                [id],
                read_workspace,
            )
            .optional()?)
    }

    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, StoreError> {
        let mut query = self.db.prepare(&format!(
            "SELECT {WORKSPACE_COLUMNS} FROM workspaces ORDER BY name, id"
        ))?;
        let rows = query.query_map([], read_workspace)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn contains_workspace_path(&self, path: &Path) -> Result<bool, StoreError> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM workspaces WHERE path = ?1)",
            [path_text(path)?],
            |row| row.get(0),
        )?)
    }

    pub fn create_session(&self, session: &Session) -> Result<(), StoreError> {
        insert_session(&self.db, session)
    }

    pub fn update_session(&self, session: &Session) -> Result<bool, StoreError> {
        write_session_update(&self.db, session)
    }

    pub fn delete_session(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self
            .db
            .execute("DELETE FROM sessions WHERE id = ?1", [id])?
            != 0)
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>, StoreError> {
        Ok(self
            .db
            .query_row(
                &format!(
                    "SELECT {SESSION_COLUMNS}, {HAS_BRAIN_PROMPT} FROM sessions WHERE id = ?1"
                ),
                [id],
                read_session,
            )
            .optional()?)
    }

    pub fn list_sessions(&self, workspace_id: Option<&str>) -> Result<Vec<Session>, StoreError> {
        let filter = if workspace_id.is_some() {
            "WHERE workspace_id = ?1"
        } else {
            ""
        };
        let mut query = self.db.prepare(&format!(
            "SELECT {SESSION_COLUMNS}, {HAS_BRAIN_PROMPT}
             FROM sessions {filter} ORDER BY updated_at_ms DESC, id"
        ))?;
        let rows = query.query_map(rusqlite::params_from_iter(workspace_id), read_session)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn append_event(&self, event: &SessionEvent) -> Result<(), StoreError> {
        insert_event(&self.db, event)
    }

    pub fn list_session_events(&self, session_id: &str) -> Result<Vec<SessionEvent>, StoreError> {
        let mut query = self.db.prepare(
            "SELECT id, session_id, request_id, timestamp_ms, kind
             FROM session_events WHERE session_id = ?1 ORDER BY sequence",
        )?;
        let rows = query.query_map([session_id], |row| {
            Ok(SessionEvent {
                id: row.get(0)?,
                session_id: row.get(1)?,
                request_id: row.get(2)?,
                timestamp_ms: row.get(3)?,
                kind: read_json(row, 4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn recover_interrupted_sessions(&self) -> Result<usize, StoreError> {
        Ok(self.db.execute(
            "UPDATE sessions SET status = ?1, updated_at_ms = MAX(updated_at_ms, ?2)
             WHERE status = ?3",
            params![
                status_text(SessionStatus::Cancelled),
                now_ms(),
                status_text(SessionStatus::Running),
            ],
        )?)
    }

    pub(crate) fn session_usages(&self) -> Result<HashMap<String, SessionUsage>, StoreError> {
        let mut query = self
            .db
            .prepare("SELECT id, usage_json FROM sessions WHERE usage_json IS NOT NULL")?;
        let usages = query.query_map([], |row| Ok((row.get(0)?, read_json(row, 1)?)))?;
        Ok(usages.collect::<Result<_, _>>()?)
    }

    pub(crate) fn record_event(
        &mut self,
        session: &Session,
        event: &SessionEvent,
        usage: Option<&SessionUsage>,
    ) -> Result<(), StoreError> {
        let transaction = self.db.transaction()?;
        write_session_update(&transaction, session)?;
        insert_event(&transaction, event)?;
        if let Some(usage) = usage {
            transaction.execute(
                "UPDATE sessions SET usage_json = ?2 WHERE id = ?1",
                params![session.id, serde_json::to_string(usage)?],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }
}

fn path_text(path: &Path) -> Result<&str, StoreError> {
    path.to_str()
        .ok_or_else(|| StoreError::InvalidPath(path.to_owned()))
}

fn access_mode_text(mode: AccessMode) -> &'static str {
    match mode {
        AccessMode::ReadOnly => "read_only",
        AccessMode::AutoExecute => "auto_execute",
    }
}

fn status_text(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Idle => "idle",
        SessionStatus::Running => "running",
        SessionStatus::Completed => "completed",
        SessionStatus::Failed => "failed",
        SessionStatus::Cancelled => "cancelled",
    }
}

fn read_json<T: DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    let text = row.get_ref(index)?.as_str()?;
    serde_json::from_str(text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(error))
    })
}

fn read_enum<T: DeserializeOwned>(row: &Row<'_>, index: usize) -> rusqlite::Result<T> {
    let text = row.get_ref(index)?.as_str()?;
    T::deserialize(StrDeserializer::<serde::de::value::Error>::new(text)).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(error))
    })
}

fn read_workspace(row: &Row<'_>) -> rusqlite::Result<Workspace> {
    Ok(Workspace {
        id: row.get(0)?,
        name: row.get(1)?,
        path: PathBuf::from(row.get::<_, String>(2)?),
        access_mode: read_enum(row, 3)?,
        default_runner: row.get(4)?,
    })
}

fn read_session(row: &Row<'_>) -> rusqlite::Result<Session> {
    let origin = read_json(row, 4)?;
    Ok(Session {
        id: row.get(0)?,
        title: row.get(1)?,
        workspace_id: row.get(2)?,
        runner_id: row.get(3)?,
        has_brain_prompt: matches!(origin, SessionOrigin::Brain { .. })
            || row.get::<_, bool>(12)?,
        origin,
        status: read_enum(row, 5)?,
        external_session_id: row.get(6)?,
        model: row.get(7)?,
        thinking_level: row.get(8)?,
        unread: row.get(9)?,
        created_at_ms: row.get(10)?,
        updated_at_ms: row.get(11)?,
    })
}

fn write_session_update(db: &Connection, session: &Session) -> Result<bool, StoreError> {
    Ok(db.execute(
        "UPDATE sessions SET title = ?2, status = ?3, external_session_id = ?4,
         model = ?5, thinking_level = ?6, unread = ?7, updated_at_ms = ?8 WHERE id = ?1",
        params![
            session.id,
            session.title,
            status_text(session.status),
            session.external_session_id,
            session.model,
            session.thinking_level,
            session.unread,
            session.updated_at_ms,
        ],
    )? != 0)
}

fn insert_session(db: &Connection, session: &Session) -> Result<(), StoreError> {
    db.execute(
        &format!(
            "INSERT INTO sessions ({SESSION_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
        ),
        params![
            session.id,
            session.title,
            session.workspace_id,
            session.runner_id,
            serde_json::to_string(&session.origin)?,
            status_text(session.status),
            session.external_session_id,
            session.model,
            session.thinking_level,
            session.unread,
            session.created_at_ms,
            session.updated_at_ms,
        ],
    )?;
    Ok(())
}

fn insert_event(db: &Connection, event: &SessionEvent) -> Result<(), StoreError> {
    db.execute(
        "INSERT INTO session_events (id, session_id, request_id, timestamp_ms, kind)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            event.id,
            event.session_id,
            event.request_id,
            event.timestamp_ms,
            serde_json::to_string(&event.kind)?,
        ],
    )?;
    Ok(())
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
