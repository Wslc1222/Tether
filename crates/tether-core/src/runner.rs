use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RunnerError {
    #[error("未找到本地 CLI 可执行文件: {0}")]
    BinaryNotFound(String),
    #[error("启动会话失败: {0}")]
    SpawnFailed(String),
    #[error("会话不存在: {0}")]
    SessionNotFound(String),
    #[error("执行出错: {0}")]
    Runtime(String),
}

/// 自动探测到的本地 CLI 运行时信息（用于极简零手填下拉菜单）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerInfo {
    pub id: String,
    pub display_name: String,
    pub binary_path: Option<PathBuf>,
    pub available: bool,
    pub detected_models: Vec<String>,
}

/// 发起或续接一次本地 CLI 执行的统一请求。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerRequest {
    pub request_id: String,
    pub session_id: String,
    pub external_session_id: Option<String>,
    pub workspace_path: PathBuf,
    pub prompt: String,
    pub model: Option<String>,
    pub thinking_level: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunnerStartResult {
    pub request_id: String,
    pub external_session_id: Option<String>,
}

/// 可插拔本地 CLI 执行器统一契约（M1 阶段实现 `agy` 与 `codex`）。
pub trait AgentRunner: Send + Sync {
    fn id(&self) -> &'static str;
    fn detect(&self) -> RunnerInfo;
    fn start(&self, req: RunnerRequest) -> Result<RunnerStartResult, RunnerError>;
    fn cancel(&self, request_id: &str) -> Result<(), RunnerError>;
    /// 生成“一键在系统终端接管”命令，不强迫用户在 App 内完成所有重度终端操作。
    fn terminal_handoff_command(&self, external_session_id: &str) -> Option<String>;
}
