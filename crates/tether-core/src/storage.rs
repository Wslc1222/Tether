use crate::{
    session::is_bot_prompt_sender, AccessMode, PermissionMode, Session, SessionChange,
    SessionChangeKind, SessionChangesPage, SessionEvent, SessionEventKind, SessionEventsPage,
    SessionOrigin, SessionScope, SessionStatus, SessionUsage, TitleGenerationConfig,
    TitleGenerationMessage, Workspace, WorkspaceGroup,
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
    #[error("scope=main 与 owner_plugin 冲突")]
    InvalidSessionScope,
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
    #[error("会话 {session_id} 中不存在事件游标 {before_id}")]
    SessionEventCursorNotFound {
        session_id: String,
        before_id: String,
    },
}

/// 只存储通过 Tether 管理的工作区、会话和事件。
pub struct SqliteStore {
    pub(crate) db: Connection,
    pub(crate) attachment_id: uuid::Uuid,
    pub(crate) attachment_root: Option<PathBuf>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS runtime_settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS workspace_groups (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    sort_order INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS workspaces (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    path TEXT NOT NULL UNIQUE,
    access_mode TEXT NOT NULL,
    default_runner TEXT,
    group_id TEXT REFERENCES workspace_groups(id) ON DELETE SET NULL,
    sort_order INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    title_customized INTEGER NOT NULL DEFAULT 0,
    title_revision INTEGER NOT NULL DEFAULT 0,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    runner_id TEXT NOT NULL,
    origin TEXT NOT NULL,
    owner_plugin TEXT,
    status TEXT NOT NULL,
    external_session_id TEXT,
    model TEXT,
    thinking_level TEXT,
    service_tier TEXT,
    permission_mode TEXT,
    unread INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    usage_json TEXT,
    last_attention_at_ms INTEGER,
    has_bot_prompt INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS sessions_updated ON sessions(updated_at_ms DESC, id);
CREATE INDEX IF NOT EXISTS sessions_workspace_updated
    ON sessions(workspace_id, updated_at_ms DESC, id);

CREATE TABLE IF NOT EXISTS session_attachments (
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, rel_path)
);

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

CREATE TABLE IF NOT EXISTS change_counters (
    name TEXT PRIMARY KEY NOT NULL,
    value INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS session_changes (
    session_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL,
    owner_plugin TEXT,
    change_seq INTEGER NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    changed_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS session_changes_seq ON session_changes(change_seq);
CREATE INDEX IF NOT EXISTS session_changes_workspace_seq
    ON session_changes(workspace_id, change_seq);
";

const WORKSPACE_COLUMNS: &str = "id, name, path, access_mode, default_runner, group_id, sort_order";
const SESSION_COLUMNS: &str = "id, title, workspace_id, runner_id, origin, status,
    external_session_id, model, thinking_level, unread, created_at_ms, updated_at_ms,
    last_attention_at_ms, service_tier, permission_mode, title_customized, owner_plugin";
const SESSION_COLUMNS_S: &str = "s.id, s.title, s.workspace_id, s.runner_id, s.origin, s.status,
    s.external_session_id, s.model, s.thinking_level, s.unread, s.created_at_ms, s.updated_at_ms,
    s.last_attention_at_ms, s.service_tier, s.permission_mode, s.title_customized, s.owner_plugin";

impl SqliteStore {
    /// 默认使用 `$XDG_DATA_HOME/tether/tether.db` 或 `~/.local/share/tether/tether.db`。
    pub fn open_default() -> Result<Self, StoreError> {
        let data_dir = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| env::home_dir().map(|home| home.join(".local/share")))
            .ok_or(StoreError::NoDataDirectory)?;
        let mut store = Self::open(data_dir.join("tether/tether.db"))?;
        store.attachment_root = Some(
            env::home_dir()
                .ok_or(StoreError::NoDataDirectory)?
                .join("Library/Application Support/Tether/attachments"),
        );
        Ok(store)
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
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut store = Self::initialize(db)?;
        store.attachment_root = Some(std::path::absolute(path)?.with_file_name("attachments"));
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::initialize(Connection::open_in_memory()?)
    }

    pub fn open_in_memory_with_attachments(root: impl AsRef<Path>) -> Result<Self, StoreError> {
        let mut store = Self::open_in_memory()?;
        store.attachment_root = Some(std::path::absolute(root)?);
        Ok(store)
    }

    fn initialize(db: Connection) -> Result<Self, StoreError> {
        db.pragma_update(None, "foreign_keys", true)?;
        db.execute_batch(SCHEMA)?;
        let transaction = db.unchecked_transaction()?;
        let has_workspace_groups: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('workspaces') WHERE name = 'group_id')",
            [],
            |row| row.get(0),
        )?;
        if !has_workspace_groups {
            transaction.execute_batch(
                "ALTER TABLE workspaces ADD COLUMN group_id TEXT
                    REFERENCES workspace_groups(id) ON DELETE SET NULL;
                 ALTER TABLE workspaces ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;
                 WITH old_order AS (
                    SELECT id, ROW_NUMBER() OVER (ORDER BY name, id) - 1 AS position FROM workspaces
                 )
                 UPDATE workspaces SET sort_order = (
                    SELECT position FROM old_order WHERE old_order.id = workspaces.id
                 );",
            )?;
        }
        let has_attention: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions')
                           WHERE name = 'last_attention_at_ms')",
            [],
            |row| row.get(0),
        )?;
        if !has_attention {
            transaction.execute_batch(
                "ALTER TABLE sessions ADD COLUMN last_attention_at_ms INTEGER;
                 UPDATE sessions SET last_attention_at_ms = (
                    SELECT MAX(e.timestamp_ms) FROM session_events e
                    WHERE e.session_id = sessions.id
                      AND json_extract(e.kind, '$.type') IN ('completed', 'failed')
                 );",
            )?;
        }
        let has_usage: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name = 'usage_json')",
            [],
            |row| row.get(0),
        )?;
        if !has_usage {
            transaction.execute("ALTER TABLE sessions ADD COLUMN usage_json TEXT", [])?;
        }
        let has_service_tier: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name = 'service_tier')",
            [],
            |row| row.get(0),
        )?;
        if !has_service_tier {
            transaction.execute("ALTER TABLE sessions ADD COLUMN service_tier TEXT", [])?;
        }
        let has_permission_mode: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name = 'permission_mode')",
            [],
            |row| row.get(0),
        )?;
        if !has_permission_mode {
            transaction.execute("ALTER TABLE sessions ADD COLUMN permission_mode TEXT", [])?;
        }
        let has_title_customized: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name = 'title_customized')",
            [],
            |row| row.get(0),
        )?;
        if !has_title_customized {
            transaction.execute(
                "ALTER TABLE sessions ADD COLUMN title_customized INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        let has_title_revision: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name = 'title_revision')",
            [],
            |row| row.get(0),
        )?;
        if !has_title_revision {
            transaction.execute(
                "ALTER TABLE sessions ADD COLUMN title_revision INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        let (has_bot, has_legacy): (bool, bool) = transaction.query_row(
            "SELECT max(name = 'has_bot_prompt'), max(name = 'has_brain_prompt')
             FROM pragma_table_info('sessions')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if !has_bot && has_legacy {
            transaction.execute(
                "ALTER TABLE sessions RENAME COLUMN has_brain_prompt TO has_bot_prompt",
                [],
            )?;
        } else if !has_bot {
            // SQLite 的 trim 默认只去掉空格。沿用原查询的 Unicode 空白和发送者判定。
            transaction.execute_batch(
                "ALTER TABLE sessions ADD COLUMN has_bot_prompt INTEGER NOT NULL DEFAULT 0;
                 UPDATE sessions SET has_bot_prompt = 1 WHERE id IN (
                    SELECT e.session_id FROM session_events e
                    WHERE json_extract(e.kind, '$.type') = 'prompt'
                      AND COALESCE(json_extract(e.kind, '$.sender'), '') NOT GLOB 'plugin:*'
                      AND lower(trim(COALESCE(json_extract(e.kind, '$.sender'), ''),
                          char(9, 10, 11, 12, 13, 32, 133, 160, 5760, 8192, 8193, 8194, 8195, 8196,
                               8197, 8198, 8199, 8200, 8201, 8202, 8232, 8233, 8239, 8287, 12288)))
                          NOT IN ('', '你', '本地', 'local', 'user')
                 );",
            )?;
        }
        for table in ["sessions", "session_changes"] {
            let exists: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name='owner_plugin')",
                [table],
                |row| row.get(0),
            )?;
            if !exists {
                transaction.execute(
                    &format!("ALTER TABLE {table} ADD COLUMN owner_plugin TEXT"),
                    [],
                )?;
            }
        }
        let has_session_counter: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM change_counters WHERE name = 'session')",
            [],
            |row| row.get(0),
        )?;
        if !has_session_counter {
            let existing: Vec<(String, String, i64)> = {
                let mut query = transaction.prepare(
                    "SELECT id, workspace_id, updated_at_ms
                     FROM sessions ORDER BY updated_at_ms ASC, id ASC",
                )?;
                let rows =
                    query.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
                rows.collect::<Result<_, _>>()?
            };
            let mut seq = 0i64;
            for (session_id, workspace_id, updated_at_ms) in existing {
                seq += 1;
                transaction.execute(
                    "INSERT INTO session_changes
                        (session_id, workspace_id, change_seq, kind, changed_at_ms, owner_plugin)
                     VALUES (?1, ?2, ?3, ?4, ?5, (SELECT owner_plugin FROM sessions WHERE id=?1))",
                    params![
                        session_id,
                        workspace_id,
                        seq,
                        change_kind_text(SessionChangeKind::Updated),
                        updated_at_ms,
                    ],
                )?;
            }
            transaction.execute(
                "INSERT INTO change_counters (name, value) VALUES ('session', ?1)",
                [seq],
            )?;
        }
        // 仅迁移历史事件一次。升级后 sender 仍是展示字段，不能用于改变会话归属。
        if transaction.execute(
            "INSERT OR IGNORE INTO runtime_settings (key,value) VALUES ('session_owner_migrated','1')", []
        )? != 0 {
            let mut prompts = transaction.prepare(
                "SELECT e.session_id, json_extract(e.kind, '$.sender') AS sender
                 FROM session_events e JOIN sessions s ON s.id = e.session_id
                 WHERE s.owner_plugin IS NULL AND json_extract(e.kind, '$.type') = 'prompt'
                   AND sender GLOB 'plugin:*'
                 ORDER BY e.sequence",
            )?;
            let mut owners = HashMap::new();
            let mut rows = prompts.query([])?;
            while let Some(row) = rows.next()? {
                let sender: String = row.get(1)?;
                let id = sender.split(':').nth(1).unwrap_or_default();
                if crate::session::is_valid_plugin_id(id) {
                    owners.entry(row.get::<_, String>(0)?).or_insert_with(|| id.to_owned());
                }
            }
            let mut update = transaction.prepare("UPDATE sessions SET owner_plugin = ?1 WHERE id = ?2")?;
            for (session, owner) in owners {
                update.execute(params![owner, session])?;
            }
            transaction.execute(
                "UPDATE session_changes AS c SET owner_plugin = s.owner_plugin
                 FROM sessions AS s WHERE c.session_id = s.id AND s.owner_plugin IS NOT NULL",
                [],
            )?;
        }
        transaction.execute(
            "INSERT OR IGNORE INTO runtime_settings (key, value) VALUES ('attachment_store_id', ?1)",
            [uuid::Uuid::new_v4().to_string()],
        )?;
        let id: String = transaction.query_row(
            "SELECT value FROM runtime_settings WHERE key='attachment_store_id'",
            [],
            |r| r.get(0),
        )?;
        let attachment_id =
            uuid::Uuid::parse_str(&id).map_err(|_| std::io::Error::other("附件库 ID 无效"))?;
        transaction.commit()?;
        Ok(Self {
            db,
            attachment_id,
            attachment_root: None,
        })
    }

    pub(crate) fn title_generation_config(&self) -> Result<TitleGenerationConfig, StoreError> {
        Ok(self
            .db
            .query_row(
                "SELECT value FROM runtime_settings WHERE key = 'title_generation'",
                [],
                |row| read_json(row, 0),
            )
            .optional()?
            .unwrap_or_default())
    }

    pub(crate) fn set_title_generation_config(
        &self,
        config: &TitleGenerationConfig,
    ) -> Result<(), StoreError> {
        self.db.execute(
            "INSERT INTO runtime_settings (key, value) VALUES ('title_generation', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [serde_json::to_string(config)?],
        )?;
        Ok(())
    }

    pub fn create_workspace(&self, workspace: &Workspace) -> Result<(), StoreError> {
        self.db.execute(
            &format!(
                "INSERT INTO workspaces ({WORKSPACE_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"
            ),
            params![
                workspace.id,
                workspace.name,
                path_text(&workspace.path)?,
                access_mode_text(workspace.access_mode),
                workspace.default_runner,
                workspace.group_id,
                workspace.sort_order,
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
        let transaction = self.db.unchecked_transaction()?;
        let sessions: Vec<String> = {
            let mut query = transaction.prepare(
                "SELECT id FROM sessions WHERE workspace_id = ?1 ORDER BY updated_at_ms ASC, id ASC",
            )?;
            let rows = query.query_map([id], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let ts = now_ms();
        for session_id in sessions {
            record_session_change(
                &transaction,
                &session_id,
                id,
                SessionChangeKind::Deleted,
                ts,
            )?;
        }
        let deleted = transaction.execute("DELETE FROM workspaces WHERE id = ?1", [id])? != 0;
        transaction.commit()?;
        Ok(deleted)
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
            "SELECT {WORKSPACE_COLUMNS} FROM workspaces
             ORDER BY group_id IS NOT NULL, group_id, sort_order, name, id"
        ))?;
        let rows = query.query_map([], read_workspace)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn next_workspace_order(&self) -> Result<i64, StoreError> {
        Ok(self.db.query_row(
            "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM workspaces WHERE group_id IS NULL",
            [],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn workspace_ids(&self, group_id: Option<&str>) -> Result<Vec<String>, StoreError> {
        let mut query = self.db.prepare(
            "SELECT id FROM workspaces WHERE group_id IS ?1 ORDER BY sort_order, name, id",
        )?;
        let rows = query.query_map([group_id], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn reorder_workspaces(
        &self,
        group_id: Option<&str>,
        workspace_ids: &[String],
    ) -> Result<(), StoreError> {
        let transaction = self.db.unchecked_transaction()?;
        {
            let mut update = transaction
                .prepare("UPDATE workspaces SET group_id = ?1, sort_order = ?2 WHERE id = ?3")?;
            for (position, id) in workspace_ids.iter().enumerate() {
                update.execute(params![group_id, position as i64, id])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn list_workspace_groups(&self) -> Result<Vec<WorkspaceGroup>, StoreError> {
        let mut query = self
            .db
            .prepare("SELECT id, name, sort_order FROM workspace_groups ORDER BY sort_order, id")?;
        let rows = query.query_map([], |row| {
            Ok(WorkspaceGroup {
                id: row.get(0)?,
                name: row.get(1)?,
                sort_order: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn create_workspace_group(
        &self,
        id: String,
        name: String,
    ) -> Result<WorkspaceGroup, StoreError> {
        let sort_order = self.db.query_row(
            "INSERT INTO workspace_groups (id, name, sort_order)
             SELECT ?1, ?2, COALESCE(MAX(sort_order) + 1, 0) FROM workspace_groups
             RETURNING sort_order",
            params![id, name],
            |row| row.get(0),
        )?;
        Ok(WorkspaceGroup {
            id,
            name,
            sort_order,
        })
    }

    pub(crate) fn contains_workspace_group(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM workspace_groups WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn rename_workspace_group(&self, id: &str, name: &str) -> Result<bool, StoreError> {
        Ok(self.db.execute(
            "UPDATE workspace_groups SET name = ?2 WHERE id = ?1",
            params![id, name],
        )? != 0)
    }

    pub(crate) fn delete_workspace_group(&self, id: &str) -> Result<bool, StoreError> {
        let transaction = self.db.unchecked_transaction()?;
        let first_position = self.next_workspace_order()?;
        transaction.execute(
            "WITH group_order AS MATERIALIZED (
                SELECT id, ROW_NUMBER() OVER (ORDER BY sort_order, name, id) - 1 AS position
                FROM workspaces WHERE group_id = ?1
             )
             UPDATE workspaces SET sort_order = ?2 + (
                SELECT position FROM group_order WHERE group_order.id = workspaces.id
             ) WHERE group_id = ?1",
            params![id, first_position],
        )?;
        let deleted = transaction.execute("DELETE FROM workspace_groups WHERE id = ?1", [id])? != 0;
        transaction.commit()?;
        Ok(deleted)
    }

    pub(crate) fn reorder_workspace_groups(&self, group_ids: &[String]) -> Result<(), StoreError> {
        let transaction = self.db.unchecked_transaction()?;
        {
            let mut update =
                transaction.prepare("UPDATE workspace_groups SET sort_order = ?1 WHERE id = ?2")?;
            for (position, id) in group_ids.iter().enumerate() {
                update.execute(params![position as i64, id])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn contains_workspace_path(&self, path: &Path) -> Result<bool, StoreError> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM workspaces WHERE path = ?1)",
            [path_text(path)?],
            |row| row.get(0),
        )?)
    }

    pub fn create_session(&self, session: &Session) -> Result<(), StoreError> {
        let transaction = self.db.unchecked_transaction()?;
        insert_session(&transaction, session)?;
        record_session_change(
            &transaction,
            &session.id,
            &session.workspace_id,
            SessionChangeKind::Created,
            session.updated_at_ms,
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn update_session(&self, session: &Session) -> Result<bool, StoreError> {
        self.update_session_with_title_edit(session, false)
    }

    pub(crate) fn update_session_with_title_edit(
        &self,
        session: &Session,
        title_edited: bool,
    ) -> Result<bool, StoreError> {
        struct SessionSnapshot {
            workspace_id: String,
            title: String,
            title_customized: bool,
            status: String,
            external_session_id: Option<String>,
            model: Option<String>,
            thinking_level: Option<String>,
            service_tier: Option<String>,
            permission_mode: Option<PermissionMode>,
            updated_at_ms: i64,
            last_attention_at_ms: Option<i64>,
        }
        let transaction = self.db.unchecked_transaction()?;
        let previous = transaction
            .query_row(
                "SELECT workspace_id, title, status, external_session_id, model, thinking_level,
                        updated_at_ms, last_attention_at_ms, service_tier, permission_mode, title_customized
                 FROM sessions WHERE id = ?1",
                [&session.id],
                |row| {
                    Ok(SessionSnapshot {
                        workspace_id: row.get(0)?,
                        title: row.get(1)?,
                        title_customized: row.get(10)?,
                        status: row.get(2)?,
                        external_session_id: row.get(3)?,
                        model: row.get(4)?,
                        thinking_level: row.get(5)?,
                        updated_at_ms: row.get(6)?,
                        last_attention_at_ms: row.get(7)?,
                        service_tier: row.get(8)?,
                        permission_mode: read_enum(row, 9).ok(),
                    })
                },
            )
            .optional()?;
        let Some(previous) = previous else {
            return Ok(false);
        };
        let title_changed = previous.title != session.title
            || previous.title_customized != session.title_customized;
        // 即使用户重新提交了相同标题，也要让此前发起的生成失效。
        if title_edited || title_changed {
            transaction.execute(
                "UPDATE sessions SET title = ?2, title_customized = ?3,
                 title_revision = title_revision + 1 WHERE id = ?1",
                params![session.id, session.title, session.title_customized],
            )?;
        }
        let updated = write_session_update(&transaction, session)?;
        let substantive_changed = title_changed
            || previous.status != status_text(session.status)
            || previous.external_session_id != session.external_session_id
            || previous.model != session.model
            || previous.thinking_level != session.thinking_level
            || previous.service_tier != session.service_tier
            || previous.permission_mode != session.permission_mode
            || previous.updated_at_ms != session.updated_at_ms
            || previous.last_attention_at_ms != session.last_attention_at_ms;
        if updated && substantive_changed {
            record_session_change(
                &transaction,
                &session.id,
                &previous.workspace_id,
                SessionChangeKind::Updated,
                session
                    .updated_at_ms
                    .max(session.last_attention_at_ms.unwrap_or(0)),
            )?;
        }
        transaction.commit()?;
        Ok(updated)
    }

    pub(crate) fn title_revision(&self, session_id: &str) -> Result<i64, StoreError> {
        Ok(self.db.query_row(
            "SELECT title_revision FROM sessions WHERE id = ?1",
            [session_id],
            |row| row.get(0),
        )?)
    }

    /// 仅在生成期间没有其他标题写入时提交，自动生成还需保护已有的手动标题。
    pub(crate) fn apply_generated_title(
        &self,
        session_id: &str,
        title: &str,
        expected_revision: i64,
        automatic: bool,
    ) -> Result<Option<Session>, StoreError> {
        let transaction = self.db.unchecked_transaction()?;
        let updated = transaction
            .query_row(
                &format!(
                    "UPDATE sessions SET title = ?2, title_customized = 0,
                 title_revision = title_revision + 1
                 WHERE id = ?1 AND title_revision = ?3 AND (NOT ?4 OR title_customized = 0)
                 RETURNING {SESSION_COLUMNS}, has_bot_prompt"
                ),
                params![session_id, title, expected_revision, automatic],
                read_session,
            )
            .optional()?;
        if let Some(session) = &updated {
            record_session_change(
                &transaction,
                session_id,
                &session.workspace_id,
                SessionChangeKind::Updated,
                now_ms(),
            )?;
        }
        transaction.commit()?;
        Ok(updated)
    }

    pub fn delete_session(&self, id: &str) -> Result<bool, StoreError> {
        let transaction = self.db.unchecked_transaction()?;
        let workspace_id: Option<String> = transaction
            .query_row(
                "SELECT workspace_id FROM sessions WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(workspace_id) = workspace_id else {
            return Ok(false);
        };
        record_session_change(
            &transaction,
            id,
            &workspace_id,
            SessionChangeKind::Deleted,
            now_ms(),
        )?;
        let deleted = transaction.execute("DELETE FROM sessions WHERE id = ?1", [id])? != 0;
        transaction.commit()?;
        Ok(deleted)
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>, StoreError> {
        Ok(self
            .db
            .prepare_cached(&format!(
                "SELECT {SESSION_COLUMNS}, has_bot_prompt FROM sessions WHERE id = ?1"
            ))?
            .query_row([id], read_session)
            .optional()?)
    }

    pub(crate) fn next_attention_at_ms(
        &self,
        workspace_id: &str,
        timestamp_ms: i64,
    ) -> Result<i64, StoreError> {
        Ok(self.db.query_row(
            "SELECT MAX(?2, COALESCE(MAX(last_attention_at_ms) + 1, ?2))
             FROM sessions WHERE workspace_id = ?1",
            params![workspace_id, timestamp_ms],
            |row| row.get(0),
        )?)
    }

    pub fn list_sessions(&self, workspace_id: Option<&str>) -> Result<Vec<Session>, StoreError> {
        self.list_sessions_scoped(workspace_id, SessionScope::All, None)
    }

    pub fn list_sessions_scoped(
        &self,
        workspace_id: Option<&str>,
        scope: SessionScope,
        owner_plugin: Option<&str>,
    ) -> Result<Vec<Session>, StoreError> {
        let filter = session_filter(scope, owner_plugin)?;
        let mut query = self.db.prepare_cached(&format!(
            "SELECT {SESSION_COLUMNS}, has_bot_prompt
             FROM sessions c WHERE (?1 IS NULL OR c.workspace_id=?1) AND {filter}
             ORDER BY updated_at_ms DESC, id"
        ))?;
        let rows = query.query_map(params![workspace_id, owner_plugin], read_session)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn list_session_changes(
        &self,
        cursor: u64,
        limit: usize,
        workspace_id: Option<&str>,
    ) -> Result<SessionChangesPage, StoreError> {
        self.list_session_changes_scoped(cursor, limit, workspace_id, SessionScope::All, None)
    }

    pub fn list_session_changes_scoped(
        &self,
        cursor: u64,
        limit: usize,
        workspace_id: Option<&str>,
        scope: SessionScope,
        owner_plugin: Option<&str>,
    ) -> Result<SessionChangesPage, StoreError> {
        let filter = session_filter(scope, owner_plugin)?;
        let limit = limit.clamp(1, 100);
        let workspace_id = workspace_id.map(str::trim).filter(|id| !id.is_empty());
        let cursor_i64 = i64::try_from(cursor).unwrap_or(i64::MAX);
        let latest_cursor = self
            .db
            .query_row(
                "SELECT value FROM change_counters WHERE name = 'session'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .unwrap_or(0)
            .max(0) as u64;

        let fetch_limit = (limit + 1) as i64;
        let mut query = self.db.prepare(&format!(
            "SELECT
                    c.change_seq,
                    c.kind,
                    c.session_id,
                    c.workspace_id,
                    c.changed_at_ms,
                    (
                        SELECT e.request_id
                        FROM session_events e
                        WHERE e.session_id = c.session_id AND e.request_id IS NOT NULL
                        ORDER BY e.sequence DESC
                        LIMIT 1
                    ),
                    {SESSION_COLUMNS_S},
                    s.has_bot_prompt
                 FROM session_changes c
                 LEFT JOIN sessions s ON s.id = c.session_id
                 WHERE c.change_seq > ?3 AND (?1 IS NULL OR c.workspace_id=?1) AND {filter}
                 ORDER BY c.change_seq ASC LIMIT ?4"
        ))?;
        let mut changes = query
            .query_map(
                params![workspace_id, owner_plugin, cursor_i64, fetch_limit],
                read_session_change,
            )?
            .collect::<Result<Vec<_>, _>>()?;

        let has_more = changes.len() > limit;
        if has_more {
            changes.truncate(limit);
        }
        let next_cursor = if has_more {
            changes.last().map_or(cursor, |item| item.cursor)
        } else {
            latest_cursor.max(cursor)
        };
        Ok(SessionChangesPage {
            cursor,
            next_cursor,
            latest_cursor,
            has_more,
            changes,
        })
    }

    pub fn append_event(&self, event: &SessionEvent) -> Result<(), StoreError> {
        // 直接导入没有运行中的 ActiveRequest；仅重放该请求。正常运行由内存预算处理。
        if matches!(
            event.kind,
            SessionEventKind::ToolCall { .. } | SessionEventKind::Plan { .. }
        ) {
            let mut budget = crate::budget::TurnBudget::default();
            let mut query=self.db.prepare_cached("SELECT kind FROM session_events WHERE session_id=?1 AND request_id IS ?2 ORDER BY sequence")?;
            for row in query.query_map(params![event.session_id, event.request_id], |row| {
                read_json(row, 0)
            })? {
                budget.accept(&mut row?);
            }
            let mut event = event.clone();
            if !budget.accept(&mut event.kind) {
                return Ok(());
            }
            return self.append_with_attachments(&event, &[]);
        }
        self.append_with_attachments(event, &[])
    }

    pub(crate) fn append_with_attachments(
        &self,
        event: &SessionEvent,
        files: &[String],
    ) -> Result<(), StoreError> {
        if is_bot_prompt(event) || !files.is_empty() {
            let transaction = self.db.unchecked_transaction()?;
            insert_event(&transaction, event, is_bot_prompt(event))?;
            register_attachments(&transaction, event, files)?;
            transaction.commit()?;
        } else {
            insert_event(&self.db, event, false)?;
        }
        Ok(())
    }

    /// 只读最近六条提示及对应正文，避免把工具、思考摘要和附件路径传入标题模型。
    pub(crate) fn title_messages(
        &self,
        session_id: &str,
    ) -> Result<Vec<TitleGenerationMessage>, StoreError> {
        let mut query = self.db.prepare_cached(
            "SELECT json_extract(kind, '$.type'), COALESCE(json_extract(kind, '$.text'), json_extract(kind, '$.summary'))
             FROM session_events WHERE session_id = ?1 AND sequence >= COALESCE((
                 SELECT sequence FROM session_events WHERE session_id = ?1
                   AND json_extract(kind, '$.type') = 'prompt'
                 ORDER BY sequence DESC LIMIT 1 OFFSET 5
             ), 0) AND json_extract(kind, '$.type') IN ('prompt', 'assistant_delta', 'completed')
             ORDER BY sequence",
        )?;
        let mut rows = query.query([session_id])?;
        let mut messages: Vec<TitleGenerationMessage> = Vec::new();
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?;
            let text: String = row.get(1)?;
            let role = if kind == "prompt" {
                "user"
            } else {
                "assistant"
            };
            if let Some(last) = messages
                .last_mut()
                .filter(|m| m.role == "assistant" && role == "assistant")
            {
                // 流式正文优先，只有未发送正文时才使用完成摘要。
                if kind == "assistant_delta" && last.text.len() < 8192 {
                    last.text.push_str(&text);
                }
            } else {
                messages.push(TitleGenerationMessage {
                    role: role.into(),
                    text,
                });
            }
        }
        Ok(messages)
    }

    pub(crate) fn has_prompt(&self, session_id: &str) -> Result<bool, StoreError> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM session_events
             WHERE session_id = ?1 AND json_extract(kind, '$.type') = 'prompt')",
            )?
            .query_row([session_id], |row| row.get(0))?)
    }

    pub(crate) fn latest_request_id(&self, session_id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT request_id FROM session_events
                 WHERE session_id = ?1 AND request_id IS NOT NULL AND request_id <> ''
                 ORDER BY sequence DESC LIMIT 1",
            )?
            .query_row([session_id], |row| row.get(0))
            .optional()?)
    }

    pub fn list_session_events(&self, session_id: &str) -> Result<Vec<SessionEvent>, StoreError> {
        let mut query = self.db.prepare(
            "SELECT id, session_id, request_id, timestamp_ms, kind
             FROM session_events WHERE session_id = ?1 ORDER BY sequence",
        )?;
        let rows = query.query_map([session_id], read_session_event)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn list_session_events_page(
        &self,
        session_id: &str,
        before_id: Option<&str>,
        limit: usize,
    ) -> Result<SessionEventsPage, StoreError> {
        let limit = limit.clamp(1, 200);
        let fetch = (limit + 1) as i64;
        let mut events: Vec<_> = if let Some(before_id) = before_id {
            let anchor: i64 = self
                .db
                .query_row(
                    "SELECT sequence FROM session_events WHERE session_id = ?1 AND id = ?2",
                    params![session_id, before_id],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or_else(|| StoreError::SessionEventCursorNotFound {
                    session_id: session_id.into(),
                    before_id: before_id.into(),
                })?;
            let mut query = self.db.prepare(
                "SELECT id, session_id, request_id, timestamp_ms, kind
                 FROM session_events WHERE session_id = ?1 AND sequence < ?2
                 ORDER BY sequence DESC LIMIT ?3",
            )?;
            let rows = query.query_map(params![session_id, anchor, fetch], read_session_event)?;
            rows.collect::<Result<_, _>>()?
        } else {
            let mut query = self.db.prepare(
                "SELECT id, session_id, request_id, timestamp_ms, kind
                 FROM session_events WHERE session_id = ?1 ORDER BY sequence DESC LIMIT ?2",
            )?;
            let rows = query.query_map(params![session_id, fetch], read_session_event)?;
            rows.collect::<Result<_, _>>()?
        };
        let has_older = events.len() > limit;
        events.truncate(limit);
        events.reverse();
        Ok(SessionEventsPage {
            events,
            has_older,
            // 有效锚点本身就是 sequence >= anchor 的第一条事件。
            has_newer: before_id.is_some(),
        })
    }

    pub(crate) fn recover_interrupted_sessions(&self) -> Result<usize, StoreError> {
        let transaction = self.db.unchecked_transaction()?;
        let interrupted: Vec<(String, String, i64)> = {
            let mut query = transaction.prepare(
                "SELECT id, workspace_id, updated_at_ms
                 FROM sessions WHERE status = ?1 ORDER BY updated_at_ms ASC, id ASC",
            )?;
            let rows = query.query_map([status_text(SessionStatus::Running)], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        if interrupted.is_empty() {
            return Ok(0);
        }
        let ts = now_ms();
        let count = transaction.execute(
            "UPDATE sessions SET status = ?1, updated_at_ms = MAX(updated_at_ms, ?2)
             WHERE status = ?3",
            params![
                status_text(SessionStatus::Cancelled),
                ts,
                status_text(SessionStatus::Running),
            ],
        )?;
        for (session_id, workspace_id, previous_updated) in interrupted {
            record_session_change(
                &transaction,
                &session_id,
                &workspace_id,
                SessionChangeKind::Updated,
                previous_updated.max(ts),
            )?;
        }
        transaction.commit()?;
        Ok(count)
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
        files: &[String],
    ) -> Result<(), StoreError> {
        let transaction = self.db.transaction()?;
        register_attachments(&transaction, event, files)?;
        write_session_update(&transaction, session)?;
        insert_event(&transaction, event, is_bot_prompt(event))?;
        if let Some(usage) = usage {
            transaction.execute(
                "UPDATE sessions SET usage_json = ?2 WHERE id = ?1",
                params![session.id, serde_json::to_string(usage)?],
            )?;
        }
        record_session_change(
            &transaction,
            &session.id,
            &session.workspace_id,
            SessionChangeKind::Updated,
            session
                .updated_at_ms
                .max(event.timestamp_ms)
                .max(session.last_attention_at_ms.unwrap_or(0)),
        )?;
        transaction.commit()?;
        Ok(())
    }
}

fn register_attachments(
    db: &Connection,
    event: &SessionEvent,
    files: &[String],
) -> Result<(), StoreError> {
    for path in files {
        db.execute("INSERT INTO session_attachments(session_id, rel_path, created_at_ms) VALUES (?1, ?2, ?3)",
            params![event.session_id, path, event.timestamp_ms])?;
    }
    Ok(())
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

fn change_kind_text(kind: SessionChangeKind) -> &'static str {
    match kind {
        SessionChangeKind::Created => "created",
        SessionChangeKind::Updated => "updated",
        SessionChangeKind::Deleted => "deleted",
    }
}

fn session_filter(
    scope: SessionScope,
    owner_plugin: Option<&str>,
) -> Result<&'static str, StoreError> {
    match (scope, owner_plugin) {
        (SessionScope::Main, Some(_)) => Err(StoreError::InvalidSessionScope),
        (_, Some(_)) => Ok("c.owner_plugin = ?2"),
        (SessionScope::Main, None) => Ok("?2 IS NULL AND c.owner_plugin IS NULL"),
        (SessionScope::Plugin, None) => Ok("?2 IS NULL AND c.owner_plugin IS NOT NULL"),
        (SessionScope::All, None) => Ok("?2 IS NULL"),
    }
}

fn next_session_change_seq(db: &Connection) -> Result<i64, StoreError> {
    db.execute(
        "INSERT INTO change_counters (name, value) VALUES ('session', 1)
         ON CONFLICT(name) DO UPDATE SET value = value + 1",
        [],
    )?;
    Ok(db.query_row(
        "SELECT value FROM change_counters WHERE name = 'session'",
        [],
        |row| row.get(0),
    )?)
}

fn record_session_change(
    db: &Connection,
    session_id: &str,
    workspace_id: &str,
    kind: SessionChangeKind,
    changed_at_ms: i64,
) -> Result<(), StoreError> {
    let seq = next_session_change_seq(db)?;
    db.execute(
        "INSERT INTO session_changes (session_id, workspace_id, change_seq, kind, changed_at_ms, owner_plugin)
         VALUES (?1, ?2, ?3, ?4, ?5, (SELECT owner_plugin FROM sessions WHERE id=?1))
         ON CONFLICT(session_id) DO UPDATE SET
             workspace_id = excluded.workspace_id,
             owner_plugin = excluded.owner_plugin,
             change_seq = excluded.change_seq,
             kind = excluded.kind,
             changed_at_ms = excluded.changed_at_ms",
        params![
            session_id,
            workspace_id,
            seq,
            change_kind_text(kind),
            changed_at_ms,
        ],
    )?;
    Ok(())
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
        group_id: row.get(5)?,
        sort_order: row.get(6)?,
    })
}

fn read_session(row: &Row<'_>) -> rusqlite::Result<Session> {
    read_session_at(row, 0)
}

fn read_session_at(row: &Row<'_>, offset: usize) -> rusqlite::Result<Session> {
    let origin = read_json(row, offset + 4)?;
    Ok(Session {
        id: row.get(offset)?,
        title: row.get(offset + 1)?,
        title_customized: row.get(offset + 15)?,
        workspace_id: row.get(offset + 2)?,
        runner_id: row.get(offset + 3)?,
        has_bot_prompt: matches!(origin, SessionOrigin::Bot { .. })
            || row.get::<_, bool>(offset + 17)?,
        owner_plugin: row.get(offset + 16)?,
        origin,
        status: read_enum(row, offset + 5)?,
        external_session_id: row.get(offset + 6)?,
        model: row.get(offset + 7)?,
        thinking_level: row.get(offset + 8)?,
        unread: row.get(offset + 9)?,
        created_at_ms: row.get(offset + 10)?,
        updated_at_ms: row.get(offset + 11)?,
        last_attention_at_ms: row.get(offset + 12)?,
        service_tier: row.get(offset + 13)?,
        permission_mode: read_enum(row, offset + 14).ok(),
    })
}

fn read_session_change(row: &Row<'_>) -> rusqlite::Result<SessionChange> {
    let cursor = row.get::<_, i64>(0)?.max(0) as u64;
    let mut kind: SessionChangeKind = read_enum(row, 1)?;
    let session_id: String = row.get(2)?;
    let workspace_id: String = row.get(3)?;
    let changed_at_ms: i64 = row.get(4)?;
    let latest_request_id: Option<String> = row.get(5)?;
    let has_session = row.get::<_, Option<String>>(6)?.is_some();
    let (session, latest_request_id) = if kind == SessionChangeKind::Deleted || !has_session {
        kind = SessionChangeKind::Deleted;
        (None, None)
    } else {
        (Some(read_session_at(row, 6)?), latest_request_id)
    };
    Ok(SessionChange {
        cursor,
        kind,
        session_id,
        workspace_id,
        changed_at_ms,
        latest_request_id,
        session,
    })
}

fn write_session_update(db: &Connection, session: &Session) -> Result<bool, StoreError> {
    Ok(db
        .prepare_cached(
            "UPDATE sessions SET status = ?2, external_session_id = ?3,
         model = ?4, thinking_level = ?5, unread = ?6, updated_at_ms = ?7,
         last_attention_at_ms = ?8, service_tier = ?9, permission_mode = ?10 WHERE id = ?1",
        )?
        .execute(params![
            session.id,
            status_text(session.status),
            session.external_session_id,
            session.model,
            session.thinking_level,
            session.unread,
            session.updated_at_ms,
            session.last_attention_at_ms,
            session.service_tier,
            session.permission_mode.map(PermissionMode::as_str),
        ])?
        != 0)
}

fn insert_session(db: &Connection, session: &Session) -> Result<(), StoreError> {
    db.execute(
        &format!(
            "INSERT INTO sessions ({SESSION_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)"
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
            session.last_attention_at_ms,
            session.service_tier,
            session.permission_mode.map(PermissionMode::as_str),
            session.title_customized,
            session.owner_plugin,
        ],
    )?;
    Ok(())
}

fn read_session_event(row: &Row<'_>) -> rusqlite::Result<SessionEvent> {
    Ok(SessionEvent {
        id: row.get(0)?,
        session_id: row.get(1)?,
        request_id: row.get(2)?,
        timestamp_ms: row.get(3)?,
        kind: read_json(row, 4)?,
    })
}

fn is_bot_prompt(event: &SessionEvent) -> bool {
    matches!(&event.kind, SessionEventKind::Prompt { sender, .. } if is_bot_prompt_sender(sender))
}

fn insert_event(db: &Connection, event: &SessionEvent, mark_bot: bool) -> Result<(), StoreError> {
    db.prepare_cached(
        "INSERT INTO session_events (id, session_id, request_id, timestamp_ms, kind)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?
    .execute(params![
        event.id,
        event.session_id,
        event.request_id,
        event.timestamp_ms,
        serde_json::to_string(&event.kind)?,
    ])?;
    if mark_bot {
        db.prepare_cached(
            "UPDATE sessions SET has_bot_prompt = 1 WHERE id = ?1 AND has_bot_prompt = 0",
        )?
        .execute([&event.session_id])?;
    }
    Ok(())
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
