use crate::{
    manager::WEB_URL_FIELD, mcp::McpServerOptions, tunnel::TunnelBridge, BotAdapter, BotConfig,
    BotConfigField, BotConfigFieldKind, BotConfigValue, BotDescriptor, BotError, BotStatus,
    BotWebNotification,
};
use async_trait::async_trait;
use std::{borrow::Cow, sync::Arc};
use tether_core::{SessionEvent, TetherRuntime};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use url::Url;

#[cfg(all(test, unix))]
pub(crate) mod tests;

const GROK: BotDescriptor = BotDescriptor {
    id: Cow::Borrowed("grok"),
    display_name: Cow::Borrowed("Grok Bot"),
    web_url: Some(Cow::Borrowed("https://grok.com")),
    web_presentation: None,
    web_notification: Some(BotWebNotification {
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
        BotConfigField {
            id: Cow::Borrowed("public_base_url"),
            label: Cow::Borrowed("公网入口 URL（Cloudflare Tunnel / Tailscale Funnel）"),
            kind: BotConfigFieldKind::Text,
            secret: false,
            required: false,
            default: None,
        },
        BotConfigField {
            id: Cow::Borrowed("local_port"),
            label: Cow::Borrowed("本地 MCP 端口（0 为自动）"),
            kind: BotConfigFieldKind::Port,
            secret: false,
            required: false,
            default: Some(BotConfigValue::Port(0)),
        },
        BotConfigField {
            id: Cow::Borrowed("bearer_token"),
            label: Cow::Borrowed("本地 MCP Bearer Token"),
            kind: BotConfigFieldKind::Text,
            secret: true,
            required: true,
            default: None,
        },
        BotConfigField {
            id: Cow::Borrowed("tunnel_command"),
            label: Cow::Borrowed("外置隧道启动命令（选填）"),
            kind: BotConfigFieldKind::Text,
            secret: false,
            required: false,
            default: None,
        },
        WEB_URL_FIELD,
    ]),
};

/// 在回环地址托管带 Bearer 鉴权的 MCP。可选隧道子进程可通过
/// `TETHER_MCP_BASE_URL` 获取实际监听地址，并保留请求的 `/mcp` 路径。
pub struct GrokBotAdapter {
    bridge: TunnelBridge,
}

impl GrokBotAdapter {
    pub fn new(runtime: Arc<TetherRuntime>) -> Self {
        Self {
            bridge: TunnelBridge::new(runtime, &GROK),
        }
    }
}

#[async_trait]
impl BotAdapter for GrokBotAdapter {
    fn descriptor(&self) -> &BotDescriptor {
        &GROK
    }

    fn subscribe_status(&self) -> watch::Receiver<BotStatus> {
        self.bridge.status.subscribe()
    }

    async fn connect(self: Arc<Self>, config: BotConfig) -> Result<(), BotError> {
        self.bridge
            .connect(&config, CancellationToken::new(), async {
                let token = config
                    .secret("bearer_token")
                    .ok_or_else(|| BotError::InvalidConfig("缺少本地 MCP Bearer Token".into()))?;
                let public = config
                    .text("public_base_url")
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(public_mcp_url)
                    .transpose()?;
                let mut options =
                    McpServerOptions::new(GROK.id.as_ref(), config.port("local_port").unwrap_or(0));
                options.bearer_token = Some(token.to_owned());
                options.bind_events(&config, crate::mcp_events::hash(token));
                Ok((options, public))
            })
            .await
    }

    async fn disconnect(&self) -> Result<(), BotError> {
        self.bridge.disconnect().await
    }

    fn push_event(&self, event: &SessionEvent) -> Result<(), BotError> {
        self.bridge.notifications.publish(event);
        Ok(())
    }
}

fn public_mcp_url(base: &str) -> Result<Url, BotError> {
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
            BotError::InvalidConfig("公网入口需要使用有效的 HTTP 或 HTTPS 地址".into())
        })?;
    if !url.path().ends_with("/mcp") {
        url.path_segments_mut()
            .expect("HTTP 地址支持路径")
            .pop_if_empty()
            .push("mcp");
    }
    Ok(url)
}
