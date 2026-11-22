use serde::{Deserialize, Serialize};

/// 会话来源：本地前台发起，或由某个可插拔云端大脑远程触发。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionOrigin {
    Local,
    Brain { brain_id: String },
}

/// 统一会话状态（用于侧栏呼吸灯与远程大脑轮询/推送）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    Running,
    Completed,
    Failed,
    Cancelled,
}

/// 统一会话实体：本地发起与远程大脑发起共享完全一致的数据模型。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub workspace_id: String,
    pub runner_id: String,
    pub origin: SessionOrigin,
    /// 会话由大脑创建，或历史中已有大脑发送的指令。
    #[serde(default)]
    pub has_brain_prompt: bool,
    pub status: SessionStatus,
    /// 底层 CLI 原生会话 ID（如 `agy --conversation <id>` 或 Codex thread ID），
    /// 用于多轮续聊与“一键在系统终端接管”。
    pub external_session_id: Option<String>,
    pub model: Option<String>,
    pub thinking_level: Option<String>,
    pub unread: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

pub fn is_local_prompt_sender(sender: &str) -> bool {
    let sender = sender.trim();
    ["", "你", "本地", "local", "user"]
        .iter()
        .any(|local| sender.eq_ignore_ascii_case(local))
}
