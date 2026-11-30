//! 可插拔云端大脑适配层（OpenAI Dot / Grok Bot / 未来任意远程入口）。
//!
//! 约束：大脑适配器只负责外部传输通道（隧道、鉴权、MCP/HTTP 协议）与
//! `tether-core` 统一会话总线之间的双向映射，不直接依赖 UI。

pub mod dot;
pub mod grok;
pub mod keychain;
pub mod manager;
pub mod mcp;
pub mod proxy;
mod tunnel;

pub use dot::DotBrainAdapter;
pub use grok::GrokBrainAdapter;
pub use keychain::{MacOsKeychainStore, MemorySecretStore, SecretStore};
pub use manager::{
    BrainConfig, BrainConfigField, BrainConfigFieldKind, BrainConfigSnapshot, BrainConfigValue,
    BrainConnectCallback, BrainDescriptor, BrainDisconnectCallback, BrainManager,
    BrainWebNotification, BrainWebPresentation, DynamicBrainAdapter, WebOnlyBrainAdapter,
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
pub enum BrainError {
    #[error("大脑配置无效: {0}")]
    InvalidConfig(String),
    #[error("无法读写大脑配置: {0}")]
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
pub enum BrainConnectionState {
    Disconnected,
    LocalReady,
    Connected,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrainStatus {
    pub brain_id: String,
    pub display_name: String,
    pub state: BrainConnectionState,
    /// 面向用户的连接详情，不得包含凭据。
    pub detail: Option<String>,
}

/// 统一大脑适配器契约：未来从 Dot 切换到 Grok Bot（或同时启用）均实现此 Trait。
#[async_trait]
pub trait BrainAdapter: Send + Sync {
    fn descriptor(&self) -> &BrainDescriptor;
    fn subscribe_status(&self) -> watch::Receiver<BrainStatus>;

    fn status(&self) -> BrainStatus {
        self.subscribe_status().borrow().clone()
    }

    /// 在 Tokio 运行时上启停服务。配置中的密钥由管理器从 SecretStore 读取。
    async fn connect(self: Arc<Self>, config: BrainConfig) -> Result<(), BrainError>;
    async fn disconnect(&self) -> Result<(), BrainError>;

    /// 将关联会话的终态事件通知给云端大脑。
    fn push_event(&self, event: &SessionEvent) -> Result<(), BrainError>;
}

struct BrainConnection {
    stop: CancellationToken,
    task: JoinHandle<Result<(), BrainError>>,
}

impl BrainConnection {
    async fn disconnect(connection: &mut Option<Self>) -> Result<(), BrainError> {
        let Some(active) = connection.as_mut() else {
            return Ok(());
        };
        active.stop.cancel();
        let result = (&mut active.task).await;
        *connection = None;
        result.map_err(|_| BrainError::ConnectionFailed("大脑连接监督任务异常退出".into()))?
    }
}

impl Drop for BrainConnection {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

fn set_status(
    status: &watch::Sender<BrainStatus>,
    state: BrainConnectionState,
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
