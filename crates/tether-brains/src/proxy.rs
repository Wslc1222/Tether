use std::collections::BTreeMap;
use tether_core::proxy::child_proxy_environment;

pub use tether_core::proxy::{parse_scutil_proxy, proxy_environment, SystemProxy};

pub(crate) async fn tunnel_proxy_environment() -> BTreeMap<String, String> {
    tokio::task::spawn_blocking(child_proxy_environment)
        .await
        .expect("读取子进程代理环境的任务失败")
}
