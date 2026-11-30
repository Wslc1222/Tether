//! 宿主与大脑层的解耦桥接契约，由 tether-app 注入真实实现。
use crate::{manifest::PluginBrainSpec, rpc::RpcError};
use serde_json::Value;
use std::{future::Future, pin::Pin, sync::Arc};

pub type BridgeFuture = Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send>>;
pub type PluginBrainHook = Arc<dyn Fn() -> BridgeFuture + Send + Sync>;

/// 允许插件通过 `app.*` / `brains.*` / `ui.show_dialog` / `ui.pick_path` 访问宿主与大脑层，
/// 同时保持 `tether-plugins` 零 UI、零大脑具体实现依赖。
pub trait HostBridge: Send + Sync {
    fn call_app(&self, _plugin_id: &str, method: &str, _params: Value) -> BridgeFuture {
        let method = method.to_owned();
        Box::pin(async move {
            Err(RpcError::unavailable(format!(
                "当前宿主未实现 {method}"
            )))
        })
    }

    fn call_brains(&self, _plugin_id: &str, method: &str, _params: Value) -> BridgeFuture {
        let method = method.to_owned();
        Box::pin(async move {
            Err(RpcError::unavailable(format!(
                "当前宿主未连接大脑管理器，无法调用 {method}"
            )))
        })
    }

    /// 启动期将插件清单中声明的 `[[brains]]` 注册进宿主的大脑管理器。
    fn register_plugin_brain(
        &self,
        _plugin_id: &str,
        _spec: PluginBrainSpec,
        _on_connect: Option<PluginBrainHook>,
        _on_disconnect: Option<PluginBrainHook>,
    ) -> Result<(), String> {
        Ok(())
    }
}

#[derive(Default)]
pub struct NoopHostBridge;

impl HostBridge for NoopHostBridge {}
