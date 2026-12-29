//! 宿主与 Bot 层的解耦桥接契约，由 tether-app 注入真实实现。
use crate::{manifest::PluginBotSpec, rpc::RpcError};
use serde_json::Value;
use std::{future::Future, pin::Pin, sync::Arc};

pub type BridgeFuture = Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send>>;
pub type PluginBotHook = Arc<dyn Fn() -> BridgeFuture + Send + Sync>;

/// 允许插件通过 `app.*` / `bots.*` / `ui.show_dialog` / `ui.pick_path` 访问宿主与 Bot 层，
/// 同时保持 `tether-plugins` 零 UI、零 Bot 具体实现依赖。
pub trait HostBridge: Send + Sync {
    fn call_app(&self, _plugin_id: &str, method: &str, _params: Value) -> BridgeFuture {
        let method = method.to_owned();
        Box::pin(async move { Err(RpcError::unavailable(format!("当前宿主未实现 {method}"))) })
    }

    /// 文件授权仅在对应视图作用域存活期间有效。弱引用不经插件 JSON 传输。
    fn call_scoped_file(
        &self,
        plugin_id: &str,
        method: &str,
        params: Value,
        _scope: Option<std::sync::Weak<()>>,
    ) -> BridgeFuture {
        self.call_app(plugin_id, method, params)
    }

    fn call_bots(&self, _plugin_id: &str, method: &str, _params: Value) -> BridgeFuture {
        let method = method.to_owned();
        Box::pin(async move {
            Err(RpcError::unavailable(format!(
                "当前宿主未连接 Bot 管理器，无法调用 {method}"
            )))
        })
    }

    /// 启动期将插件清单中声明的 `[[bots]]` 注册进宿主的 Bot 管理器。
    fn register_plugin_bot(
        &self,
        _plugin_id: &str,
        _spec: PluginBotSpec,
        _on_connect: Option<PluginBotHook>,
        _on_disconnect: Option<PluginBotHook>,
    ) -> Result<(), String> {
        Ok(())
    }
}

#[derive(Default)]
pub struct NoopHostBridge;

impl HostBridge for NoopHostBridge {}
