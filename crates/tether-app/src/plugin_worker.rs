use std::{
    collections::BTreeMap,
    future, io,
    path::PathBuf,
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
#[cfg(target_os = "macos")]
use tether_plugins::PluginWebViewEvent;
use tether_plugins::{
    FileContext, FilePresentation, HostBridge, PluginAppState, PluginAppearance, PluginChange,
    PluginDiscoveryIssue, PluginHost, PluginHostEvent, PluginSlot, PluginSnapshot, RichBlockOutput,
    RpcError,
};
use tokio::{
    runtime::Builder,
    sync::{broadcast, oneshot, watch},
};

#[cfg(test)]
mod tests;

mod bridge;
use crate::runner_mcp::RunnerMcpHandle;
use bridge::DesktopBridge;
use tether_bots::BotManager;

pub(crate) struct AppCall {
    pub scope: Option<std::sync::Weak<()>>,
    pub plugin: String,
    pub method: String,
    pub params: Value,
    pub reply: oneshot::Sender<Result<Value, RpcError>>,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum PluginOperation {
    SetEnabled(String, bool),
    Install(PathBuf),
    Uninstall(String),
}

#[derive(Clone, Default)]
pub(crate) struct PluginCatalog {
    pub(crate) scan: u64,
    pub(crate) changes: Arc<CatalogChanges>,
    pub(crate) install_root: Option<PathBuf>,
    pub(crate) plugins: BTreeMap<String, Arc<PluginSnapshot>>,
    pub(crate) issues: Arc<[PluginDiscoveryIssue]>,
    pub(crate) error: Option<String>,
}

// watch 可能跨过多个批次。各类变更保留最近一次版本，慢消费者也不会漏掉可见更新。
#[derive(Clone, Default)]
pub(crate) struct CatalogChanges {
    pub(crate) revision: u64,
    pub(crate) global: u64,
    pub(crate) slots: BTreeMap<(String, PluginSlot), u64>,
    pub(crate) logs: BTreeMap<String, u64>,
    pub(crate) contexts: BTreeMap<String, u64>,
    pub(crate) status: BTreeMap<String, u64>,
    pub(crate) tags: u64,
    pub(crate) annotations: u64,
    pub(crate) settings: u64,
}

impl CatalogChanges {
    pub(crate) fn record(&mut self, event: PluginHostEvent) {
        let PluginHostEvent { plugin_id, change } = event;
        match change {
            PluginChange::Render(slot) => {
                self.slots.insert((plugin_id, slot), self.revision);
            }
            PluginChange::Logs => {
                self.logs.insert(plugin_id, self.revision);
            }
            PluginChange::ViewContext => {
                self.contexts.insert(plugin_id, self.revision);
            }
            PluginChange::StatusItems => {
                self.status.insert(plugin_id, self.revision);
            }
            PluginChange::SessionTags => self.tags = self.revision,
            PluginChange::TurnAnnotations => self.annotations = self.revision,
            PluginChange::Settings => self.settings = self.revision,
            PluginChange::SessionNotifications => {}
            PluginChange::Removed => {
                self.slots.retain(|(id, _), _| id != &plugin_id);
                self.logs.remove(&plugin_id);
                self.contexts.remove(&plugin_id);
                self.status.remove(&plugin_id);
                self.global = self.revision;
            }
            PluginChange::Enabled(_)
            | PluginChange::State(_)
            | PluginChange::Badge => self.global = self.revision,
        }
    }
}

type RequestResult = Result<(), String>;
type FilePlacement = Box<dyn FnOnce(&str) -> FilePresentation + Send>;
#[cfg(target_os = "macos")]
type WebViewReply = oneshot::Sender<Result<Value, RpcError>>;

enum Request {
    Manage(PluginOperation, oneshot::Sender<RequestResult>),
    DesktopAction {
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
    Visible(String, PluginSlot, bool),
    Surface(String, String, tether_plugins::SurfaceMode, bool),
    Render(
        String,
        String,
        String,
        oneshot::Sender<Result<RichBlockOutput, String>>,
    ),
    OpenFile(
        PathBuf,
        Option<String>,
        FileContext,
        FilePlacement,
        oneshot::Sender<bool>,
    ),
    Runtime(Box<RuntimeEvent>),
    App(PluginAppState),
    Appearance(PluginAppearance),
    #[cfg(target_os = "macos")]
    ActiveWebView(Option<String>, u64),
    #[cfg(target_os = "macos")]
    WebViewInit(String, WebViewReply),
    #[cfg(target_os = "macos")]
    WebViewRpc(String, String, Value, WebViewReply),
}

pub(crate) struct PluginStartup {
    pub(crate) worker: PluginWorker,
    pub(crate) updates: watch::Receiver<PluginCatalog>,
    pub(crate) calls: Receiver<AppCall>,
    pub(crate) stopped: mpsc::Receiver<()>,
}

pub(crate) struct PluginWorker {
    requests: Sender<Request>,
    app: PluginAppState,
    appearance: Option<crate::ui::palette::AppearanceKey>,
    #[cfg(target_os = "macos")]
    pub(crate) webview_events: Receiver<(u64, PluginWebViewEvent)>,
}

impl PluginWorker {
    pub(crate) fn start(
        runtime: Arc<TetherRuntime>,
        manager: Option<Arc<BotManager>>,
        discover: impl FnOnce(Arc<TetherRuntime>, Arc<dyn HostBridge>) -> io::Result<PluginHost>
            + Send
            + 'static,
    ) -> io::Result<PluginStartup> {
        let executor = Builder::new_current_thread().enable_all().build()?;
        let (requests, receive) = unbounded();
        let (send, updates) = watch::channel(PluginCatalog::default());
        let (calls_send, calls) = unbounded();
        #[cfg(target_os = "macos")]
        let (webview_send, webview_events) = unbounded();
        let (finished, stopped) = mpsc::channel();

        thread::Builder::new()
            .name("tether-plugins".into())
            .spawn(move || {
                executor.block_on(async move {
                    let runner_mcp = match RunnerMcpHandle::start(runtime.clone()).await {
                        Ok(handle) => Some(handle),
                        Err(error) => {
                            eprintln!("启动本地 Runner MCP 服务失败：{error}");
                            None
                        }
                    };
                    let mut audit = runtime.bot_tools.subscribe_audit();
                    let mut statuses = manager.as_ref().map(|manager| manager.status_events());
                    let bridge = Arc::new(DesktopBridge { manager, calls: calls_send });
                    let host = match discover(runtime, bridge) {
                        Ok(host) => Arc::new(host),
                        Err(error) => {
                            if let Some(handle) = runner_mcp {
                                handle.shutdown().await;
                            }
                            send.send_modify(|catalog| catalog.error = Some(format!("发现插件失败：{error}")));
                            return;
                        }
                    };
                    let mut changes = publish_discovery(&host, &send).await;
                    #[cfg(target_os = "macos")]
                    let mut webview_updates = host.subscribe_webview_events();
                    #[cfg(target_os = "macos")]
                    let mut active_generation = 0;
                    loop {
                        let webview_event = async {
                            #[cfg(target_os = "macos")]
                            return webview_updates.recv().await;
                            #[cfg(not(target_os = "macos"))]
                            future::pending::<()>().await
                        };
                        let request = tokio::select! {
                            _event = webview_event => {
                                #[cfg(target_os = "macos")]
                                if let Ok(event) = _event {
                                    let _ = webview_send.try_send((active_generation, event));
                                }
                                continue;
                            }
                            request = receive.recv() => {
                                let Ok(request) = request else { break };
                                if receive.is_closed() { break; }
                                request
                            }
                            event = audit.recv() => {
                                if let Ok(event) = event { host.push_bot_audit(event); }
                                continue;
                            }
                            status = async {
                                match &mut statuses {
                                    Some(receiver) => receiver.recv().await,
                                    None => future::pending().await,
                                }
                            } => {
                                match status {
                                    Ok(status) => host.push_bot_status(serde_json::json!(status)),
                                    Err(broadcast::error::RecvError::Closed) => statuses = None,
                                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                                }
                                continue;
                            }
                            change = changes.recv() => {
                                let first = match change {
                                    Ok(event) => Some(event),
                                    Err(broadcast::error::RecvError::Lagged(_)) => None,
                                    Err(broadcast::error::RecvError::Closed) => break,
                                };
                                publish_changes(&host, &send, first, &mut changes);
                                continue;
                            }
                        };
                                match request {
                                    Request::Manage(operation, reply) => {
                                        // 在请求循环中按入队顺序等待管理操作，避免旧操作覆盖新的用户选择。
                                        let _ = reply.send(operation.apply(&host).await);
                                    }
                                    Request::DesktopAction { plugin_id, action_id, payload, source, slot, reply } => {
                                        let host = host.clone();
                                        tokio::spawn(async move {
                                            let result = host.dispatch_action_from(&plugin_id, action_id, payload, source, slot).await;
                                            let _ = reply.send(result.map_err(|e| e.to_string()));
                                        });
                                    }
                                    Request::Surface(id, entry, mode, visible) => {
                                        if visible { let _ = host.ensure_started(&id).await; }
                                        host.surface_changed(&id, &entry, mode, visible);
                                    }
                                    Request::Visible(id, slot, visible) => {
                                        if visible { let _ = host.ensure_started(&id).await; }
                                        let _ = host.set_slot_visible(&id, slot, visible);
                                    }
                                    Request::Render(plugin, language, code, reply) => {
                                        let host = host.clone();
                                        tokio::spawn(async move {
                                            let _ = reply.send(host.render_rich_block(&plugin, &language, &code).await);
                                        });
                                    }
                                    Request::OpenFile(path, anchor, context, presentation, reply) => {
                                        let host = host.clone();
                                        tokio::spawn(async move {
                                            let handled = host.open_file_routed(
                                                &path, anchor.as_deref(), Some(context), |id| Some(presentation(id)),
                                            ).await;
                                            let _ = reply.send(handled);
                                        });
                                    }
                                    Request::SaveSettings(plugin, values, reply) => {
                                        let host = host.clone();
                                        tokio::task::spawn_blocking(move || {
                                            let result = host.save_plugin_settings(&plugin, values).map_err(|error| error.to_string());
                                            let _ = reply.send(result);
                                        });
                                    }
                                    Request::ClearSetting(plugin, key, reply) => {
                                        let host = host.clone();
                                        tokio::task::spawn_blocking(move || {
                                            let result = host.clear_plugin_setting(&plugin, &key).map_err(|error| error.to_string());
                                            let _ = reply.send(result);
                                        });
                                    }
                                    Request::Runtime(event) => host.push_runtime_event(*event),
                                    Request::App(state) => host.push_app_state(state),
                                    Request::Appearance(value) => host.push_appearance(value),
                                    #[cfg(target_os = "macos")]
                                    Request::ActiveWebView(id, generation) => {
                                        // 清空切换前的广播积压，避免快速往返同一插件时交付旧事件。
                                        let _ = host.set_active_webview(None);
                                        webview_updates = host.subscribe_webview_events();
                                        active_generation = generation;
                                        if let Some(id) = id {
                                            if let Err(error) = host.set_active_webview(Some(&id)) {
                                                eprintln!("激活插件网页失败：{error}");
                                            }
                                        }
                                    }
                                    #[cfg(target_os = "macos")]
                                    Request::WebViewInit(id, reply) => {
                                        let _ = reply.send(host.webview_init_payload(&id));
                                    }
                                    #[cfg(target_os = "macos")]
                                    Request::WebViewRpc(id, method, params, reply) => {
                                        if method == "events.subscribe" {
                                            let _ = reply.send(host.call_webview_rpc(&id, &method, params).await);
                                        } else {
                                            let host = host.clone();
                                            tokio::spawn(async move {
                                                let _ = reply.send(host.call_webview_rpc(&id, &method, params).await);
                                            });
                                        }
                                    }
                                }
                    }
                    if let Some(handle) = runner_mcp {
                        handle.shutdown().await;
                    }
                    let _ = host.stop_all().await;
                });
                let _ = finished.send(());
            })?;
        Ok(PluginStartup {
            worker: Self {
                requests,
                app: PluginAppState::default(),
                appearance: None,
                #[cfg(target_os = "macos")]
                webview_events,
            },
            updates,
            calls,
            stopped,
        })
    }

    pub(crate) fn surface_changed(
        &self,
        id: &str,
        entry: &str,
        mode: tether_plugins::SurfaceMode,
        visible: bool,
    ) {
        let _ = self
            .requests
            .try_send(Request::Surface(id.into(), entry.into(), mode, visible));
    }

    pub(crate) fn set_visible(&self, id: &str, slot: PluginSlot, visible: bool) {
        let _ = self
            .requests
            .try_send(Request::Visible(id.to_owned(), slot, visible));
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn set_active_webview(&self, plugin_id: Option<String>, generation: u64) {
        let _ = self
            .requests
            .try_send(Request::ActiveWebView(plugin_id, generation));
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn webview_init(&self, plugin_id: String, reply: WebViewReply) {
        let _ = self
            .requests
            .try_send(Request::WebViewInit(plugin_id, reply));
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn webview_rpc(
        &self,
        plugin_id: String,
        method: String,
        params: Value,
        reply: WebViewReply,
    ) {
        let _ = self
            .requests
            .try_send(Request::WebViewRpc(plugin_id, method, params, reply));
    }

    pub(crate) fn render_rich_block(
        &self,
        plugin: String,
        lang: String,
        code: String,
    ) -> oneshot::Receiver<Result<RichBlockOutput, String>> {
        let (reply, receive) = oneshot::channel();
        let _ = self
            .requests
            .try_send(Request::Render(plugin, lang, code, reply));
        receive
    }

    pub(crate) fn manage(
        &self,
        operation: PluginOperation,
    ) -> Option<oneshot::Receiver<RequestResult>> {
        self.request(|reply| Request::Manage(operation, reply))
    }

    pub(crate) fn open_file(
        &self,
        path: PathBuf,
        anchor: Option<String>,
        context: FileContext,
        presentation: impl FnOnce(&str) -> FilePresentation + Send + 'static,
    ) -> oneshot::Receiver<bool> {
        let (reply, receive) = oneshot::channel();
        let _ = self.requests.try_send(Request::OpenFile(
            path,
            anchor,
            context,
            Box::new(presentation),
            reply,
        ));
        receive
    }

    pub(crate) fn dispatch_action(
        &self,
        plugin_id: String,
        action_id: String,
        payload: Value,
        source: &'static str,
        slot: Option<PluginSlot>,
    ) -> Option<oneshot::Receiver<RequestResult>> {
        self.request(|reply| Request::DesktopAction {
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
            let _ = requests.try_send(Request::Runtime(Box::new(event.clone())));
        }
    }

    pub(crate) fn push_app_state(&mut self, app: PluginAppState) {
        if self.app != app {
            self.app = app.clone();
            let _ = self.requests.try_send(Request::App(app));
        }
    }

    pub(crate) fn push_appearance(&mut self, palette: crate::ui::palette::Palette) {
        let key = palette.key();
        if self.appearance != Some(key) {
            self.appearance = Some(key);
            let _ = self
                .requests
                .try_send(Request::Appearance(palette.appearance()));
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
    async fn apply(self, host: &Arc<PluginHost>) -> RequestResult {
        match self {
            Self::SetEnabled(id, false) => host.stop_plugin(&id).await,
            Self::SetEnabled(id, true) => {
                if host.snapshot(&id).is_some_and(|s| {
                    s.manifest.entry.is_some()
                        && s.manifest.activation == tether_plugins::ActivationMode::Startup
                }) {
                    host.start_plugin(&id).await
                } else {
                    host.set_plugin_enabled(&id, true)
                }
            }
            Self::Uninstall(id) => host.uninstall_plugin(&id).await,
            Self::Install(path) => {
                let host = host.clone();
                return tokio::task::spawn_blocking(move || host.install_plugin(&path))
                    .await
                    .map_err(|e| e.to_string())?
                    .map(|_| ())
                    .map_err(|e| e.to_string());
            }
        }
        .map_err(|e| e.to_string())
    }
}

fn publish_changes(
    host: &PluginHost,
    updates: &watch::Sender<PluginCatalog>,
    first: Option<PluginHostEvent>,
    changes: &mut broadcast::Receiver<PluginHostEvent>,
) {
    let mut batch = Vec::new();
    if let Some(event) = first {
        batch.push(event);
        // 只取唤醒时已就绪的事件，持续写入不能饿死其他请求。
        for _ in 0..changes.len() {
            match changes.try_recv() {
                Ok(event) => batch.push(event),
                Err(broadcast::error::TryRecvError::Lagged(_)) => {
                    batch.clear();
                    break;
                }
                Err(_) => break,
            }
        }
    }
    if batch.is_empty() {
        // 接收端落后时，从当前游标重新订阅，再读取全量快照。
        *changes = changes.resubscribe();
        let plugins = snapshot_map(host.list_plugins());
        updates.send_modify(|catalog| {
            let revision = catalog.changes.revision + 1;
            catalog.changes = Arc::new(CatalogChanges {
                revision,
                global: revision,
                ..Default::default()
            });
            catalog.plugins = plugins;
        });
        return;
    }
    let mut snapshots = BTreeMap::new();
    for event in &batch {
        snapshots
            .entry(event.plugin_id.clone())
            .or_insert_with(|| host.snapshot(&event.plugin_id).map(Arc::new));
    }
    updates.send_modify(|catalog| {
        let summary = Arc::make_mut(&mut catalog.changes);
        summary.revision += 1;
        for (id, snapshot) in snapshots {
            if let Some(snapshot) = snapshot {
                catalog.plugins.insert(id, snapshot);
            } else {
                catalog.plugins.remove(&id);
            }
        }
        for event in batch {
            summary.record(event);
        }
    });
}

async fn publish_discovery(
    host: &PluginHost,
    updates: &watch::Sender<PluginCatalog>,
) -> broadcast::Receiver<PluginHostEvent> {
    let changes = host.subscribe();
    host.start_enabled_plugins().await;
    let plugins = snapshot_map(host.list_plugins());
    updates.send_modify(|catalog| {
        catalog.scan += 1;
        catalog.install_root = host.install_root().map(ToOwned::to_owned);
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
