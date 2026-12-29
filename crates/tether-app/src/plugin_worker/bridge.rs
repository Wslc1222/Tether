use std::{borrow::Cow, sync::Arc};

use gpui_kit::base::async_util::Sender;
use serde_json::{json, Value};
use tether_bots::{
    BotConfigField, BotConfigFieldKind, BotConfigValue, BotConnectCallback, BotDescriptor,
    BotDisconnectCallback, BotError, BotManager, BotWebNotification, BotWebPresentation,
    DynamicBotAdapter,
};
use tether_plugins::{BridgeFuture, HostBridge, PluginBotHook, PluginBotSpec, RpcError};
use tokio::sync::oneshot;

use super::AppCall;

pub(super) struct DesktopBridge {
    pub manager: Option<Arc<BotManager>>,
    pub calls: Sender<AppCall>,
}

impl HostBridge for DesktopBridge {
    fn call_app(&self, plugin_id: &str, method: &str, params: Value) -> BridgeFuture {
        self.call_scoped_file(plugin_id, method, params, None)
    }

    fn call_scoped_file(
        &self,
        plugin_id: &str,
        method: &str,
        params: Value,
        scope: Option<std::sync::Weak<()>>,
    ) -> BridgeFuture {
        let (reply, receive) = oneshot::channel();
        let sent = self.calls.try_send(AppCall {
            scope,
            plugin: plugin_id.into(),
            method: method.into(),
            params,
            reply,
        });
        Box::pin(async move {
            sent.map_err(|_| RpcError::unavailable("窗口已关闭"))?;
            receive
                .await
                .map_err(|_| RpcError::unavailable("窗口已关闭"))?
        })
    }

    fn call_bots(&self, _: &str, method: &str, params: Value) -> BridgeFuture {
        let manager = self.manager.clone();
        let method = method.to_owned();
        Box::pin(async move {
            let manager = manager.ok_or_else(|| RpcError::unavailable("Bot 管理器尚未就绪"))?;
            if method == "bots.list" {
                return Ok(json!({"bots": manager.descriptors(), "statuses": manager.statuses()}));
            }
            let id = params["bot_id"]
                .as_str()
                .ok_or_else(|| RpcError::invalid_params("缺少 bot_id"))?
                .to_owned();
            match method.as_str() {
                "bots.connect" => manager.connect(&id).await,
                "bots.disconnect" => manager.disconnect(&id).await,
                "bots.get_config" | "bots.set_config" => {
                    return tokio::task::spawn_blocking(move || {
                        if method == "bots.set_config" {
                            let values = params
                                .get("values")
                                .and_then(Value::as_object)
                                .ok_or_else(|| RpcError::invalid_params("缺少 values"))?;
                            for (key, value) in values {
                                let value = serde_json::from_value(value.clone()).map_err(|e| {
                                    RpcError::invalid_params(format!("配置值无效：{e}"))
                                })?;
                                manager
                                    .set_config_value(&id, key, value)
                                    .map_err(|e| RpcError::invalid_params(e.to_string()))?;
                            }
                        }
                        manager
                            .config(&id)
                            .map(|config| json!(config))
                            .map_err(|e| RpcError::internal(e.to_string()))
                    })
                    .await
                    .map_err(|e| RpcError::internal(e.to_string()))?;
                }
                _ => return Err(RpcError::not_found(method)),
            }
            .map_err(|e| RpcError::internal(e.to_string()))?;
            Ok(json!({}))
        })
    }

    fn register_plugin_bot(
        &self,
        _: &str,
        spec: PluginBotSpec,
        connect: Option<PluginBotHook>,
        disconnect: Option<PluginBotHook>,
    ) -> Result<(), String> {
        let manager = self.manager.as_ref().ok_or("Bot 管理器尚未就绪")?;
        let strings = |items: Vec<String>| Cow::Owned(items.into_iter().map(Cow::Owned).collect());
        let fields = spec
            .fields
            .into_iter()
            .map(|field| {
                let kind = match field.kind.as_str() {
                    "text" => BotConfigFieldKind::Text,
                    "port" => BotConfigFieldKind::Port,
                    "web_url" => BotConfigFieldKind::WebUrl,
                    other => return Err(format!("未知 Bot 字段类型：{other}")),
                };
                let default = match (kind, field.default) {
                    (BotConfigFieldKind::Port, Some(port)) => Some(BotConfigValue::Port(
                        port.parse().map_err(|_| "无效默认端口")?,
                    )),
                    (_, value) => value.map(BotConfigValue::Text),
                };
                Ok(BotConfigField {
                    id: field.id.into(),
                    label: field.label.into(),
                    kind,
                    default,
                    secret: field.secret,
                    required: field.required,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let descriptor = BotDescriptor {
            id: spec.id.into(),
            display_name: spec.display_name.into(),
            fields: fields.into(),
            web_url: spec.web_url.map(Into::into),
            web_presentation: spec.web_presentation.map(|rule| BotWebPresentation {
                route_prefix: rule.route_prefix.map(Into::into),
                excluded_routes: strings(rule.excluded_routes),
                target: rule.target.into(),
                content: rule.content.into(),
                required: strings(rule.required),
                flush_overlay: rule.flush_overlay.map(Into::into),
                collapse_variable: rule.collapse_variable.map(Into::into),
            }),
            web_notification: spec.web_notification.map(|rule| BotWebNotification {
                busy_selectors: strings(rule.busy_selectors),
                latest_message_selectors: strings(rule.latest_message_selectors),
                incoming_message_selectors: strings(rule.incoming_message_selectors),
                outgoing_message_selectors: strings(rule.outgoing_message_selectors),
                message_container_selectors: strings(rule.message_container_selectors),
            }),
        };
        let callback = |hook: PluginBotHook| -> BotDisconnectCallback {
            Arc::new(move || {
                let result = hook();
                Box::pin(async move {
                    result
                        .await
                        .map(|_| ())
                        .map_err(|e| BotError::ConnectionFailed(e.message))
                })
            })
        };
        let connect = connect.map(|hook| -> BotConnectCallback {
            let call = callback(hook);
            Arc::new(move |_| call())
        });
        manager
            .register_adapter(Arc::new(DynamicBotAdapter::new(
                descriptor,
                connect,
                disconnect.map(callback),
            )))
            .map_err(|e| e.to_string())
    }
}
