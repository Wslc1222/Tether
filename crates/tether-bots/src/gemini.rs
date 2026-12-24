use crate::{
    manager::WEB_URL_FIELD, mcp::McpServerOptions, oauth::OAuth, tunnel::TunnelBridge, BotAdapter,
    BotConfig, BotConfigField, BotConfigFieldKind, BotConfigValue, BotDescriptor, BotError,
    BotStatus, BotWebNotification, BotWebPresentation, SecretStore,
};
use async_trait::async_trait;
use std::{
    borrow::Cow,
    sync::{Arc, LazyLock, Mutex, Weak},
};
use tether_core::{SessionEvent, TetherRuntime};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use url::Url;

#[cfg(test)]
mod tests;

const WEB_URL: &str = "https://gemini.google.com/agent";

static GEMINI: LazyLock<BotDescriptor> = LazyLock::new(|| BotDescriptor {
    id: Cow::Borrowed("gemini"),
    display_name: Cow::Borrowed("Gemini Agent"),
    web_url: Some(Cow::Borrowed(WEB_URL)),
    web_presentation: Some(BotWebPresentation {
        route_prefix: Some(Cow::Borrowed("/")),
        excluded_routes: Cow::Borrowed(&[
            Cow::Borrowed("/login"),
            Cow::Borrowed("/customize"),
            Cow::Borrowed("/gemini-spark"),
            Cow::Borrowed("/browser-settings"),
            Cow::Borrowed("/personalization-settings"),
            Cow::Borrowed("/usage"),
            Cow::Borrowed("/sharing"),
            Cow::Borrowed("/import"),
            Cow::Borrowed("/gems"),
            Cow::Borrowed("/library"),
            Cow::Borrowed("/scheduled"),
            Cow::Borrowed("/notebooks"),
        ]),
        target: Cow::Borrowed("bard-sidenav"),
        content: Cow::Borrowed("bard-sidenav-content"),
        required: Cow::Borrowed(&[
            Cow::Borrowed("bard-sidenav-container"),
            Cow::Borrowed("bard-sidenav"),
            Cow::Borrowed("bard-sidenav-content"),
        ]),
        flush_overlay: None,
        collapse_variable: None,
    }),
    web_notification: Some(BotWebNotification {
        busy_selectors: Cow::Borrowed(&[
            Cow::Borrowed("button[aria-label*='Stop' i]"),
            Cow::Borrowed("button[aria-label*='停止']"),
            Cow::Borrowed("[data-testid='vega-turn-list'] [aria-busy='true']"),
            Cow::Borrowed("[data-testid='vega-response-bubble'] [aria-busy='true']"),
            Cow::Borrowed("infinite-scroller.chat-history [aria-busy='true']"),
        ]),
        latest_message_selectors: Cow::Borrowed(&[
            Cow::Borrowed("[data-testid='vega-response-bubble']"),
            Cow::Borrowed("[data-test-id='model-response']"),
            Cow::Borrowed("model-response message-content"),
            Cow::Borrowed("model-response"),
        ]),
        incoming_message_selectors: Cow::Borrowed(&[
            Cow::Borrowed("[data-testid='vega-response-bubble']"),
            Cow::Borrowed("model-response"),
        ]),
        outgoing_message_selectors: Cow::Borrowed(&[
            Cow::Borrowed("[data-test-id='user-query']"),
            Cow::Borrowed("[data-testid='vega-user-bubble']"),
            Cow::Borrowed("user-query"),
        ]),
        message_container_selectors: Cow::Borrowed(&[
            Cow::Borrowed("[data-testid='vega-turn-list']"),
            Cow::Borrowed("infinite-scroller.chat-history"),
            Cow::Borrowed("main [role='log']"),
            Cow::Borrowed("main.chat-app"),
            Cow::Borrowed("main"),
        ]),
    }),
    fields: Cow::Owned(vec![
        BotConfigField {
            id: Cow::Borrowed("public_base_url"),
            label: Cow::Borrowed("公网入口 URL（HTTPS，如 https://mcp.example.com）"),
            kind: BotConfigFieldKind::Text,
            secret: false,
            required: true,
            default: None,
        },
        BotConfigField {
            id: Cow::Borrowed("auth_passcode"),
            label: Cow::Borrowed("OAuth 授权配对口令"),
            kind: BotConfigFieldKind::Text,
            secret: true,
            required: true,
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
            id: Cow::Borrowed("tunnel_command"),
            label: Cow::Borrowed("外置隧道启动命令（选填）"),
            kind: BotConfigFieldKind::Text,
            secret: false,
            required: false,
            default: None,
        },
        BotConfigField {
            id: Cow::Borrowed("oauth_client_id"),
            label: Cow::Borrowed("OAuth 静态客户端 ID（选填）"),
            kind: BotConfigFieldKind::Text,
            secret: false,
            required: false,
            default: None,
        },
        BotConfigField {
            id: Cow::Borrowed("oauth_client_secret"),
            label: Cow::Borrowed("OAuth 静态客户端密钥（选填）"),
            kind: BotConfigFieldKind::Text,
            secret: true,
            required: false,
            default: None,
        },
        BotConfigField {
            default: Some(BotConfigValue::Text(WEB_URL.into())),
            ..WEB_URL_FIELD
        },
    ]),
});

pub struct GeminiBotAdapter {
    bridge: TunnelBridge,
    secrets: Arc<dyn SecretStore>,
    active: Mutex<Option<(Weak<OAuth>, CancellationToken)>>,
}

impl GeminiBotAdapter {
    pub fn new(runtime: Arc<TetherRuntime>, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            bridge: TunnelBridge::new(runtime, &GEMINI),
            secrets,
            active: Mutex::default(),
        }
    }
}

#[async_trait]
impl BotAdapter for GeminiBotAdapter {
    fn descriptor(&self) -> &BotDescriptor {
        &GEMINI
    }

    fn subscribe_status(&self) -> watch::Receiver<BotStatus> {
        self.bridge.status.subscribe()
    }

    async fn connect(self: Arc<Self>, config: BotConfig) -> Result<(), BotError> {
        let stop = CancellationToken::new();
        self.bridge
            .connect(&config, stop.clone(), async {
                let mut public = config
                    .text("public_base_url")
                    .and_then(|raw| Url::parse(raw.trim()).ok())
                    .filter(|url| {
                        url.scheme() == "https"
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.query().is_none()
                            && url.fragment().is_none()
                            && matches!(url.path(), "/" | "/mcp" | "/mcp/")
                    })
                    .ok_or_else(|| {
                        BotError::InvalidConfig(
                            "公网入口须为不含凭据的 HTTPS 根地址或 /mcp 地址".into(),
                        )
                    })?;
                public.set_path("/mcp");
                let oauth = OAuth::open(&config, &public, self.secrets.clone()).await?;
                *self.active.lock().unwrap() = Some((Arc::downgrade(&oauth), stop));
                let mut options = McpServerOptions::new(
                    GEMINI.id.as_ref(),
                    config.port("local_port").unwrap_or(0),
                );
                oauth.mount(&mut options);
                options.subscriptions = Some(config.subscriptions.clone());
                Ok((options, Some(public)))
            })
            .await
    }

    fn binds_grants(&self, field: &str) -> bool {
        matches!(field, "public_base_url" | "oauth_client_id")
    }

    fn invalidate_grants(&self) -> Result<(), BotError> {
        if let Some((oauth, stop)) = self.active.lock().unwrap().take() {
            if let Some(oauth) = oauth.upgrade() {
                oauth.revoke();
                stop.cancel();
                crate::set_status(
                    &self.bridge.status,
                    crate::BotConnectionState::Disconnected,
                    None,
                );
            }
        }
        self.secrets.delete(crate::oauth::ACCOUNT)
    }

    async fn disconnect(&self) -> Result<(), BotError> {
        self.bridge.disconnect().await
    }

    fn push_event(&self, event: &SessionEvent) -> Result<(), BotError> {
        self.bridge.notifications.publish(event);
        Ok(())
    }
}
