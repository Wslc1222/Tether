//! 可插拔云端大脑适配层（OpenAI Dot / Grok Bot / 未来任意远程入口）。
//!
//! 约束：大脑适配器只负责外部传输通道（隧道、鉴权、MCP/HTTP 协议）与
//! `tether-core` 统一会话总线之间的双向映射，不直接依赖 UI。

use serde::{Deserialize, Serialize};
use tether_core::SessionEvent;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum BrainError {
    #[error("大脑配置不完整: {0}")]
    InvalidConfig(String),
    #[error("隧道或连接失败: {0}")]
    ConnectionFailed(String),
    #[error("推送事件失败: {0}")]
    NotifyFailed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrainConnectionState {
    Disconnected,
    LocalReady,
    Connected,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrainStatus {
    pub brain_id: String,
    pub display_name: String,
    pub state: BrainConnectionState,
    pub detail: Option<String>,
}

/// 统一大脑适配器契约：未来从 Dot 切换到 Grok Bot（或同时启用）均实现此 Trait。
pub trait BrainAdapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn status(&self) -> BrainStatus;
    fn connect(&self) -> Result<(), BrainError>;
    fn disconnect(&self) -> Result<(), BrainError>;
    /// 将本机会话事件反向通知给云端大脑（如 MCP Events / Webhook）。
    fn push_event(&self, event: &SessionEvent) -> Result<(), BrainError>;
}

/// OpenAI Dot 适配器配置（M2 实现：复用官方 `tunnel-client` + 系统代理继承 + Keychain 密钥）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DotBrainConfig {
    pub tunnel_id: String,
    pub local_port: u16,
    /// 实际运行密钥由 macOS Keychain 托管，不写入配置文件。
    pub keychain_account: String,
}

/// Grok Bot 适配器配置（M3 实现：Cloudflare Tunnel / Tailscale Funnel + Streamable HTTP MCP）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrokBrainConfig {
    pub public_base_url: String,
    pub local_port: u16,
    /// Bearer Token 由 macOS Keychain 托管，不写入配置文件。
    pub keychain_account: String,
}
