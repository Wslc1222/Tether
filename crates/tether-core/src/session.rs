use crate::PermissionMode;
use serde::{Deserialize, Serialize};

/// 会话来源：本地前台发起，或由某个可插拔云端 Bot 远程触发。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionOrigin {
    Local,
    #[serde(rename = "bot", alias = "brain")]
    Bot {
        #[serde(alias = "brain_id")]
        bot_id: String,
    },
}

/// 会话发现范围，归属与发起来源独立。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionScope {
    #[default]
    All,
    Main,
    Plugin,
}

/// 统一会话状态（用于侧栏呼吸灯与远程 Bot 轮询/推送）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    Running,
    Completed,
    Failed,
    Cancelled,
}

/// 统一会话实体：本地发起与远程 Bot 发起共享完全一致的数据模型。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub title_customized: bool,
    pub workspace_id: String,
    pub runner_id: String,
    pub origin: SessionOrigin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_plugin: Option<String>,
    /// 会话由 Bot 创建，或历史中已有 Bot 发送的指令。
    #[serde(default, alias = "has_brain_prompt")]
    pub has_bot_prompt: bool,
    pub status: SessionStatus,
    /// 底层 CLI 原生会话 ID（如 `agy --conversation <id>` 或 Codex thread ID），
    /// 用于多轮续聊与“一键在系统终端接管”。
    pub external_session_id: Option<String>,
    pub model: Option<String>,
    pub thinking_level: Option<String>,
    #[serde(default)]
    pub service_tier: Option<String>,
    /// 会话权限覆盖，省略时跟随全局默认权限。
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    pub unread: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// 最近完成、失败或出现待处理控制请求的侧栏排序时间。
    #[serde(default)]
    pub last_attention_at_ms: Option<i64>,
}

impl Session {
    pub(crate) fn new(
        workspace_id: &str,
        runner_id: &str,
        origin: SessionOrigin,
        title: String,
        model: Option<String>,
        thinking_level: Option<String>,
    ) -> Self {
        let now = crate::storage::now_ms();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            title,
            title_customized: false,
            workspace_id: workspace_id.into(),
            runner_id: runner_id.into(),
            has_bot_prompt: matches!(origin, SessionOrigin::Bot { .. }),
            origin,
            owner_plugin: None,
            status: SessionStatus::Idle,
            external_session_id: None,
            model,
            thinking_level,
            service_tier: None,
            permission_mode: None,
            unread: false,
            created_at_ms: now,
            updated_at_ms: now,
            last_attention_at_ms: None,
        }
    }
}

/// 会话变更类型（供远程 Bot 增量同步）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionChangeKind {
    Created,
    Updated,
    Deleted,
}

/// 单条会话增量变更记录（按会话聚合到最新序号）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionChange {
    pub cursor: u64,
    pub kind: SessionChangeKind,
    pub session_id: String,
    pub workspace_id: String,
    pub changed_at_ms: i64,
    pub latest_request_id: Option<String>,
    pub session: Option<Session>,
}

/// 会话增量同步分页结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionChangesPage {
    pub cursor: u64,
    pub next_cursor: u64,
    pub latest_cursor: u64,
    pub has_more: bool,
    pub changes: Vec<SessionChange>,
}

/// 插件清单和历史会话归属使用同一标识符规则。
pub fn is_valid_plugin_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub fn is_local_prompt_sender(sender: &str) -> bool {
    let sender = sender.trim();
    ["", "你", "本地", "local", "user"]
        .iter()
        .any(|local| sender.eq_ignore_ascii_case(local))
}

pub fn is_bot_prompt_sender(sender: &str) -> bool {
    !sender.starts_with("plugin:") && !is_local_prompt_sender(sender)
}
