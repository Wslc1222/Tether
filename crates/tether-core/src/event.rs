use serde::{Deserialize, Serialize};

/// 单条会话事件（持久化至本地 SQLite 并实时广播给 GPUI 与大脑适配器）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEvent {
    pub id: String,
    pub session_id: String,
    pub request_id: Option<String>,
    pub timestamp_ms: i64,
    pub kind: SessionEventKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEventKind {
    /// 用户或远程大脑发送的原始指令
    Prompt { sender: String, text: String },
    /// 模型思考摘要（默认折叠展示）
    ThoughtDelta { text: String },
    /// 正文流式回复
    AssistantDelta { text: String },
    /// 工具调用步骤（文件读写、命令执行等）
    ToolCall {
        tool_name: String,
        summary: String,
        ok: Option<bool>,
    },
    /// 本轮请求完成
    Completed {
        summary: String,
        changed_files: Vec<String>,
    },
    /// 请求失败或被取消
    Failed { message: String },
    Cancelled,
}
