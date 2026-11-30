use crate::{
    manager::WEB_URL_FIELD,
    mcp::{McpNotifications, McpServer, McpServerOptions},
    set_status,
    tunnel::{self, TunnelProcess},
    BrainAdapter, BrainConfig, BrainConfigField, BrainConfigFieldKind, BrainConfigValue,
    BrainConnection, BrainConnectionState, BrainDescriptor, BrainError, BrainStatus,
    BrainWebNotification,
};
use async_trait::async_trait;
use std::{borrow::Cow, future, sync::Arc};
use tether_core::{SessionEvent, TetherRuntime};
use tokio::sync::{watch, Mutex, Notify};
use tokio_util::sync::CancellationToken;
use url::Url;

#[cfg(all(test, unix))]
mod tests;

const GROK: BrainDescriptor = BrainDescriptor {
    id: Cow::Borrowed("grok"),
    display_name: Cow::Borrowed("Grok Bot"),
    web_url: Some(Cow::Borrowed("https://grok.com")),
    web_presentation: None,
    web_notification: Some(BrainWebNotification {
        busy_selectors: Cow::Borrowed(&[
            Cow::Borrowed("button[aria-label*='Stop' i]"),
            Cow::Borrowed("button[aria-label*='停止']"),
            Cow::Borrowed("[aria-busy='true']"),
        ]),
        latest_message_selectors: Cow::Borrowed(&[
            Cow::Borrowed("main article"),
            Cow::Borrowed("[data-testid*='message' i]"),
        ]),
        incoming_message_selectors: Cow::Borrowed(&[
            Cow::Borrowed("[data-message-author-role='assistant']"),
            Cow::Borrowed("[data-role='assistant']"),
            Cow::Borrowed("[data-sender='assistant']"),
        ]),
        outgoing_message_selectors: Cow::Borrowed(&[
            Cow::Borrowed("[data-message-author-role='user']"),
            Cow::Borrowed("[data-role='user']"),
            Cow::Borrowed("[data-sender='user']"),
        ]),
        message_container_selectors: Cow::Borrowed(&[
            Cow::Borrowed("main [role='log']"),
            Cow::Borrowed("main"),
        ]),
    }),
    fields: Cow::Borrowed(&[
        BrainConfigField {
            id: Cow::Borrowed("public_base_url"),
            label: Cow::Borrowed("公网入口 URL（Cloudflare Tunnel / Tailscale Funnel）"),
            kind: BrainConfigFieldKind::Text,
            secret: false,
            required: false,
            default: None,
        },
        BrainConfigField {
            id: Cow::Borrowed("local_port"),
            label: Cow::Borrowed("本地 MCP 端口（0 为自动）"),
            kind: BrainConfigFieldKind::Port,
            secret: false,
            required: false,
            default: Some(BrainConfigValue::Port(0)),
        },
        BrainConfigField {
            id: Cow::Borrowed("bearer_token"),
            label: Cow::Borrowed("本地 MCP Bearer Token"),
            kind: BrainConfigFieldKind::Text,
            secret: true,
            required: true,
            default: None,
        },
        BrainConfigField {
            id: Cow::Borrowed("tunnel_command"),
            label: Cow::Borrowed("外置隧道启动命令（选填）"),
            kind: BrainConfigFieldKind::Text,
            secret: false,
            required: false,
            default: None,
        },
        WEB_URL_FIELD,
    ]),
};

/// 在回环地址托管带 Bearer 鉴权的 MCP。可选隧道子进程可通过
/// `TETHER_MCP_BASE_URL` 获取实际监听地址，并保留请求的 `/mcp` 路径。
pub struct GrokBrainAdapter {
    runtime: Arc<TetherRuntime>,
    status: watch::Sender<BrainStatus>,
    notifications: McpNotifications,
    connection: Mutex<Option<BrainConnection>>,
}

impl GrokBrainAdapter {
    pub fn new(runtime: Arc<TetherRuntime>) -> Self {
        Self {
            runtime,
            status: watch::channel(BrainStatus {
                brain_id: GROK.id.as_ref().into(),
                display_name: GROK.display_name.as_ref().into(),
                state: BrainConnectionState::Disconnected,
                detail: None,
            })
            .0,
            notifications: McpNotifications::default(),
            connection: Mutex::new(None),
        }
    }
}

#[async_trait]
impl BrainAdapter for GrokBrainAdapter {
    fn descriptor(&self) -> &BrainDescriptor {
        &GROK
    }

    fn subscribe_status(&self) -> watch::Receiver<BrainStatus> {
        self.status.subscribe()
    }

    async fn connect(self: Arc<Self>, config: BrainConfig) -> Result<(), BrainError> {
        let mut connection = self.connection.lock().await;
        if let Some(active) = connection.as_mut() {
            if !active.task.is_finished()
                && !active.stop.is_cancelled()
                && self.status.borrow().state != BrainConnectionState::Error
            {
                return Ok(());
            }
            let _ = (&mut active.task).await;
            *connection = None;
        }
        let result: Result<BrainConnection, BrainError> = async {
            let token = config.secret("bearer_token").ok_or_else(|| {
                BrainError::InvalidConfig("缺少本地 MCP Bearer Token".into())
            })?;
            let public = config.text("public_base_url").map(str::trim)
                .filter(|value| !value.is_empty())
                .map(public_mcp_url).transpose()?;
            let command = if let Some(value) = config.text("tunnel_command").map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let argv = shlex::split(value)
                    .filter(|args| args.first().is_some_and(|program| !program.trim().is_empty()))
                    .ok_or_else(|| BrainError::InvalidConfig("外置隧道启动命令格式不正确".into()))?;
                let mut command = tunnel::command(&argv[0]).await;
                command.args(&argv[1..]);
                Some(command)
            } else {
                None
            };

            let observed = Arc::new(Notify::new());
            let request = observed.clone();
            let mut options = McpServerOptions::new(
                GROK.id.as_ref(),
                config.port("local_port").unwrap_or(0),
            );
            options.bearer_token = Some(token.to_owned());
            options.on_request = Some(Arc::new(move || request.notify_one()));
            options.notifications = self.notifications.clone();
            let mcp = McpServer::start(self.runtime.clone(), options).await?;
            let mut tunnel = if let Some(mut command) = command {
                command.env("TETHER_MCP_BASE_URL", format!("http://{}", mcp.local_addr()));
                match TunnelProcess::spawn(command) {
                    Ok(child) => Some(child),
                    Err(error) => {
                        let _ = mcp.shutdown().await;
                        return Err(BrainError::ConnectionFailed(format!("无法启动外置隧道（{error}）")));
                    }
                }
            } else {
                None
            };
            let mut detail = format!("本地 MCP 已监听 {}", mcp.endpoint());
            if let Some(public) = public {
                detail.push_str(&format!(" · 公网 MCP {public}"));
            }
            set_status(&self.status, BrainConnectionState::LocalReady, Some(detail.clone()));
            let status = self.status.clone();
            let stop = CancellationToken::new();
            let cancel = stop.clone();
            let task = tokio::spawn(async move {
                let failure = {
                    let exit = async {
                        match tunnel.as_mut() {
                            Some(child) => child.wait().await,
                            None => future::pending().await,
                        }
                    };
                    tokio::pin!(exit);
                    let mut connected = false;
                    loop {
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => break None,
                            exit = &mut exit => break Some(match exit {
                                Ok(exit) => format!("外置隧道已退出（{exit}）"),
                                Err(error) => format!("无法等待外置隧道退出（{error}）"),
                            }),
                            _ = observed.notified(), if !connected => {
                                connected = true;
                                set_status(&status, BrainConnectionState::Connected, Some(detail.clone()));
                            }
                        }
                    }
                };
                let cleanup = if let Some(child) = tunnel {
                    child.cleanup().await.map_err(|error| {
                        BrainError::ConnectionFailed(format!("无法清理外置隧道（{error}）"))
                    })
                } else {
                    Ok(())
                };
                let shutdown = mcp.shutdown().await;
                if let Some(message) = failure {
                    set_status(&status, BrainConnectionState::Error, Some(message));
                }
                cleanup.and(shutdown)
            });
            Ok(BrainConnection { stop, task })
        }.await;
        match result {
            Ok(active) => {
                *connection = Some(active);
                Ok(())
            }
            Err(error) => {
                set_status(
                    &self.status,
                    BrainConnectionState::Error,
                    Some(error.to_string()),
                );
                Err(error)
            }
        }
    }

    async fn disconnect(&self) -> Result<(), BrainError> {
        let mut connection = self.connection.lock().await;
        let result = BrainConnection::disconnect(&mut connection).await;
        set_status(&self.status, BrainConnectionState::Disconnected, None);
        result
    }

    fn push_event(&self, event: &SessionEvent) -> Result<(), BrainError> {
        self.notifications.publish(event);
        Ok(())
    }
}

fn public_mcp_url(base: &str) -> Result<Url, BrainError> {
    let mut url = Url::parse(base.trim_end_matches('/'))
        .ok()
        .filter(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
        .ok_or_else(|| {
            BrainError::InvalidConfig("公网入口需要使用有效的 HTTP 或 HTTPS 地址".into())
        })?;
    if !url.path().ends_with("/mcp") {
        url.path_segments_mut()
            .expect("HTTP 地址支持路径")
            .pop_if_empty()
            .push("mcp");
    }
    Ok(url)
}
