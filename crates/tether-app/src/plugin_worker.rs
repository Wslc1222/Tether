use std::{
    collections::BTreeMap,
    future, io,
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

use gpui_kit::{
    base::async_util::{unbounded, Receiver, Sender},
    App,
};
use serde_json::Value;
use tether_core::{RuntimeEvent, TetherRuntime};
use tether_plugins::{
    PluginAppState, PluginChange, PluginDiscoveryIssue, PluginHost, PluginHostError,
    PluginHostEvent, PluginSlot, PluginSnapshot, PluginUiEffect,
};
use tokio::{
    runtime::Builder,
    sync::{broadcast, oneshot, watch},
    task::JoinSet,
};

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum PluginOperation {
    Start(String),
    Stop(String),
    Reload(String),
    ReloadAll,
    Rediscover,
}

#[derive(Clone, Default)]
pub(crate) struct PluginCatalog {
    pub(crate) scan: u64,
    pub(crate) plugins: BTreeMap<String, Arc<PluginSnapshot>>,
    pub(crate) issues: Arc<[PluginDiscoveryIssue]>,
    pub(crate) error: Option<String>,
}

type RequestResult = Result<(), String>;

enum Request {
    Manage(PluginOperation, oneshot::Sender<RequestResult>),
    Action {
        plugin_id: String,
        action_id: String,
        payload: Value,
        source: &'static str,
        slot: Option<PluginSlot>,
        reply: oneshot::Sender<RequestResult>,
    },
    SaveSettings(
        String,
        BTreeMap<String, Value>,
        oneshot::Sender<RequestResult>,
    ),
    ClearSetting(String, String, oneshot::Sender<RequestResult>),
    Runtime(RuntimeEvent),
    App(PluginAppState),
}

pub(crate) struct PluginStartup {
    pub(crate) worker: PluginWorker,
    pub(crate) updates: watch::Receiver<PluginCatalog>,
    pub(crate) effects: Receiver<(String, PluginUiEffect)>,
    pub(crate) stopped: mpsc::Receiver<()>,
}

pub(crate) struct PluginWorker {
    requests: Sender<Request>,
    app: PluginAppState,
}

impl PluginWorker {
    pub(crate) fn start(
        runtime: Arc<TetherRuntime>,
        discover: impl Fn(Arc<TetherRuntime>) -> io::Result<PluginHost> + Send + Sync + 'static,
    ) -> io::Result<PluginStartup> {
        let executor = Builder::new_current_thread().enable_all().build()?;
        let (requests, receive) = unbounded();
        let (send, updates) = watch::channel(PluginCatalog::default());
        let (effect_send, effects) = unbounded();
        let (finished, stopped) = mpsc::channel();
        let discover = Arc::new(discover);
        thread::Builder::new()
            .name("tether-plugins".into())
            .spawn(move || {
                executor.block_on(async move {
                    let (mut host, mut changes) = match discover(runtime.clone()) {
                        Ok(host) => {
                            let changes = publish_discovery(&host, &send).await;
                            (Some(Arc::new(host)), Some(changes))
                        }
                        Err(error) => {
                            send.send_modify(|catalog| catalog.error = Some(format!("发现插件失败：{error}")));
                            (None, None)
                        }
                    };
                    let mut operations = JoinSet::new();
                    let mut app = PluginAppState::default();
                    loop {
                        tokio::select! {
                            request = receive.recv() => {
                                let Ok(request) = request else { break };
                                if receive.is_closed() {
                                    break;
                                }
                                match request {
                                    Request::Manage(operation, reply) => {
                                        let host = host.clone();
                                        let runtime = runtime.clone();
                                        let discover = discover.clone();
                                        // 窗口在上一次管理操作完成前会禁用管理按钮。
                                        operations.spawn(async move {
                                            let (replacement, result) = operation.run(host, move || discover(runtime)).await;
                                            (replacement, result, reply)
                                        });
                                    }
                                    Request::Action { plugin_id, action_id, payload, source, slot, reply } => {
                                        let result = host.as_ref().ok_or_else(|| "插件宿主尚未就绪".into())
                                            .and_then(|host| host.dispatch_action_from(&plugin_id, action_id, payload, source, slot)
                                                .map_err(|error| error.to_string()));
                                        let _ = reply.send(result);
                                    }
                                    Request::SaveSettings(plugin, values, reply) => {
                                        let host = host.clone();
                                        tokio::task::spawn_blocking(move || {
                                            let result = host.ok_or_else(|| "插件宿主尚未就绪".into())
                                                .and_then(|host| host.save_plugin_settings(&plugin, values).map_err(|error| error.to_string()));
                                            let _ = reply.send(result);
                                        });
                                    }
                                    Request::ClearSetting(plugin, key, reply) => {
                                        let host = host.clone();
                                        tokio::task::spawn_blocking(move || {
                                            let result = host.ok_or_else(|| "插件宿主尚未就绪".into())
                                                .and_then(|host| host.clear_plugin_setting(&plugin, &key).map_err(|error| error.to_string()));
                                            let _ = reply.send(result);
                                        });
                                    }
                                    Request::Runtime(event) => {
                                        if let Some(host) = &host {
                                            host.push_runtime_event(event);
                                        }
                                    }
                                    Request::App(state) => {
                                        if let Some(host) = &host {
                                            host.push_app_state(state.clone());
                                        }
                                        app = state;
                                    }
                                }
                            }
                            change = async {
                                match &mut changes {
                                    Some(changes) => changes.recv().await,
                                    None => future::pending().await,
                                }
                            } => {
                                let active = host.as_ref().expect("订阅来自当前插件宿主");
                                match change {
                                    Ok(change) => {
                                        if let PluginChange::UiEffect(effect) = change.change {
                                            let _ = effect_send.try_send((change.plugin_id, effect));
                                        } else if let Some(snapshot) = active.snapshot(&change.plugin_id) {
                                            send.send_modify(|catalog| {
                                                catalog.plugins.insert(change.plugin_id, Arc::new(snapshot));
                                            });
                                        }
                                    }
                                    Err(broadcast::error::RecvError::Lagged(_)) => {
                                        let plugins = snapshot_map(active.list_plugins());
                                        send.send_modify(|catalog| catalog.plugins = plugins);
                                    }
                                    Err(broadcast::error::RecvError::Closed) => changes = None,
                                }
                            }
                            Some(operation) = operations.join_next() => {
                                if let Ok((replacement, result, reply)) = operation {
                                    if let Some(replacement) = replacement {
                                        replacement.push_app_state(app.clone());
                                        changes = Some(publish_discovery(&replacement, &send).await);
                                        host = Some(Arc::new(replacement));
                                    }
                                    let _ = reply.send(result);
                                }
                            }
                        }
                    }
                    while operations.join_next().await.is_some() {}
                    if let Some(host) = host {
                        let _ = host.stop_all().await;
                    }
                });
                let _ = finished.send(());
            })?;
        Ok(PluginStartup {
            worker: Self {
                requests,
                app: PluginAppState::default(),
            },
            updates,
            effects,
            stopped,
        })
    }

    pub(crate) fn manage(
        &self,
        operation: PluginOperation,
    ) -> Option<oneshot::Receiver<RequestResult>> {
        self.request(|reply| Request::Manage(operation, reply))
    }

    pub(crate) fn dispatch_action(
        &self,
        plugin_id: String,
        action_id: String,
        payload: Value,
        source: &'static str,
        slot: Option<PluginSlot>,
    ) -> Option<oneshot::Receiver<RequestResult>> {
        self.request(|reply| Request::Action {
            plugin_id,
            action_id,
            payload,
            source,
            slot,
            reply,
        })
    }

    pub(crate) fn save_plugin_settings(
        &self,
        plugin: String,
        values: BTreeMap<String, Value>,
    ) -> Option<oneshot::Receiver<RequestResult>> {
        self.request(|reply| Request::SaveSettings(plugin, values, reply))
    }

    pub(crate) fn clear_plugin_setting(
        &self,
        plugin: String,
        key: String,
    ) -> Option<oneshot::Receiver<RequestResult>> {
        self.request(|reply| Request::ClearSetting(plugin, key, reply))
    }

    fn request(
        &self,
        make_request: impl FnOnce(oneshot::Sender<RequestResult>) -> Request,
    ) -> Option<oneshot::Receiver<RequestResult>> {
        let (reply, result) = oneshot::channel();
        self.requests.try_send(make_request(reply)).ok()?;
        Some(result)
    }

    pub(crate) fn relay_runtime_events(&self) -> impl Fn(&RuntimeEvent) + Send + 'static + use<> {
        let requests = self.requests.clone();
        move |event| {
            if matches!(
                event,
                RuntimeEvent::SessionEventAppended(_)
                    | RuntimeEvent::SessionUpserted(_)
                    | RuntimeEvent::UsageUpdated { .. }
                    | RuntimeEvent::RunnerListUpdated(_)
                    | RuntimeEvent::AccountUpdated(_)
            ) {
                let _ = requests.try_send(Request::Runtime(event.clone()));
            }
        }
    }

    pub(crate) fn push_app_state(&mut self, app: PluginAppState) {
        if self.app != app {
            self.app = app.clone();
            let _ = self.requests.try_send(Request::App(app));
        }
    }

    pub(crate) fn observe_app_quit(&self, stopped: mpsc::Receiver<()>, cx: &App) {
        let requests = self.requests.clone();
        cx.on_app_quit(move |_| {
            requests.close();
            // GPUI 的异步退出宽限比插件进程组的回收宽限短。
            let _ = stopped.recv_timeout(Duration::from_secs(2));
            future::ready(())
        })
        .detach();
    }
}

impl Drop for PluginWorker {
    fn drop(&mut self) {
        self.requests.close();
    }
}

impl PluginOperation {
    async fn run(
        self,
        host: Option<Arc<PluginHost>>,
        discover: impl FnOnce() -> io::Result<PluginHost>,
    ) -> (Option<PluginHost>, Result<(), String>) {
        if self == Self::Rediscover {
            return match discover() {
                Ok(replacement) => {
                    let result = match host {
                        Some(host) => lifecycle_result(host.stop_all().await),
                        None => Ok(()),
                    };
                    (Some(replacement), result)
                }
                Err(error) => (None, Err(error.to_string())),
            };
        }
        let Some(host) = host else {
            return (None, Err("插件宿主尚未就绪".into()));
        };
        let result = match self {
            Self::Start(id) => host.start_plugin(&id).await,
            Self::Stop(id) => host.stop_plugin(&id).await,
            Self::Reload(id) => host.reload_plugin(&id).await,
            Self::ReloadAll => return (None, lifecycle_result(host.reload_all().await)),
            Self::Rediscover => unreachable!(),
        };
        (None, result.map_err(|error| error.to_string()))
    }
}

async fn publish_discovery(
    host: &PluginHost,
    updates: &watch::Sender<PluginCatalog>,
) -> broadcast::Receiver<PluginHostEvent> {
    let changes = host.subscribe();
    let plugins = host.list_plugins();
    let ids: Vec<_> = plugins
        .iter()
        .map(|plugin| plugin.manifest.id.clone())
        .collect();
    for id in ids {
        let _ = host.start_plugin(&id).await;
    }
    let plugins = snapshot_map(host.list_plugins());
    updates.send_modify(|catalog| {
        catalog.scan += 1;
        catalog.plugins = plugins;
        catalog.issues = host.discovery_issues().into();
        catalog.error = None;
    });
    changes
}

fn snapshot_map(plugins: Vec<PluginSnapshot>) -> BTreeMap<String, Arc<PluginSnapshot>> {
    plugins
        .into_iter()
        .map(|snapshot| (snapshot.manifest.id.clone(), Arc::new(snapshot)))
        .collect()
}

fn lifecycle_result(errors: BTreeMap<String, PluginHostError>) -> Result<(), String> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors
            .into_values()
            .map(|error| error.to_string())
            .collect::<Vec<_>>()
            .join("；"))
    }
}
