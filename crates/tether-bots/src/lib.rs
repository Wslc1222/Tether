//! 可插拔云端 Bot 适配层（OpenAI Dot / Grok Bot / Gemini Agent）。
//!
//! 约束：Bot 适配器只负责外部传输通道（隧道、鉴权、MCP/HTTP 协议）与
//! `tether-core` 统一会话总线之间的双向映射，不直接依赖 UI。

pub mod dot;
pub mod gemini;
pub mod grok;
pub mod keychain;
pub mod manager;
pub mod mcp;
mod mcp_events;
mod oauth;
pub mod proxy;
mod tunnel;

pub use dot::DotBotAdapter;
pub use gemini::GeminiBotAdapter;
pub use grok::GrokBotAdapter;
pub use keychain::{MacOsKeychainStore, MemorySecretStore, SecretStore};
pub use manager::{
    BotConfig, BotConfigField, BotConfigFieldKind, BotConfigSnapshot, BotConfigValue,
    BotConnectCallback, BotDescriptor, BotDisconnectCallback, BotManager, BotWebNotification,
    BotWebPresentation, DynamicBotAdapter, WebOnlyBotAdapter,
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tether_core::SessionEvent;
use thiserror::Error;
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;

/// 错误会显示在界面上，消息不得包含凭据。
#[derive(Debug, Error)]
pub enum BotError {
    #[error("Bot 配置无效: {0}")]
    InvalidConfig(String),
    #[error("无法读写 Bot 配置: {0}")]
    ConfigStorage(String),
    #[error("凭据存储失败: {0}")]
    SecretStorage(String),
    #[error("隧道或连接失败: {0}")]
    ConnectionFailed(String),
    #[error("推送事件失败: {0}")]
    NotifyFailed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotConnectionState {
    Disconnected,
    LocalReady,
    Connected,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotStatus {
    pub bot_id: String,
    pub display_name: String,
    pub state: BotConnectionState,
    /// 面向用户的连接详情，不得包含凭据。
    pub detail: Option<String>,
}

/// 统一 Bot 适配器契约：未来从 Dot 切换到 Grok Bot（或同时启用）均实现此 Trait。
#[async_trait]
pub trait BotAdapter: Send + Sync {
    fn descriptor(&self) -> &BotDescriptor;
    fn subscribe_status(&self) -> watch::Receiver<BotStatus>;

    fn status(&self) -> BotStatus {
        self.subscribe_status().borrow().clone()
    }

    /// 在 Tokio 运行时上启停服务。配置中的密钥由管理器从 SecretStore 读取。
    async fn connect(self: Arc<Self>, config: BotConfig) -> Result<(), BotError>;
    async fn disconnect(&self) -> Result<(), BotError>;

    /// 除密钥外，哪些公开配置字段参与授权绑定。
    fn binds_grants(&self, _field: &str) -> bool {
        false
    }

    /// 密钥或授权绑定被替换或清除时，撤销旧凭据派生的授权。
    fn invalidate_grants(&self) -> Result<(), BotError> {
        Ok(())
    }

    /// 将关联会话的终态事件通知给云端 Bot。
    fn push_event(&self, event: &SessionEvent) -> Result<(), BotError>;
}

struct BotConnection {
    stop: CancellationToken,
    task: JoinHandle<Result<(), BotError>>,
}

impl BotConnection {
    async fn disconnect(connection: &mut Option<Self>) -> Result<(), BotError> {
        let Some(active) = connection.as_mut() else {
            return Ok(());
        };
        active.stop.cancel();
        let result = (&mut active.task).await;
        *connection = None;
        result.map_err(|_| BotError::ConnectionFailed("Bot 连接监督任务异常退出".into()))?
    }
}

impl Drop for BotConnection {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

fn set_status(
    status: &watch::Sender<BotStatus>,
    state: BotConnectionState,
    detail: Option<String>,
) {
    status.send_if_modified(|current| {
        if current.state == state && current.detail == detail {
            return false;
        }
        current.state = state;
        current.detail = detail;
        true
    });
}
