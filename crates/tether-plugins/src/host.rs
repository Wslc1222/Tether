mod focus;
mod install;
mod process;
mod remote;

use crate::{
    bridge::{HostBridge, NoopHostBridge, PluginBotHook},
    manifest,
    rpc::{RpcClient, RpcError, RpcFrame},
    settings::{visible_settings, PluginSettingsError, PluginSettingsStore, Settings},
    ui::{BadgeState, PluginSlot, RichBlockOutput, StatusItem, UiNode},
    ActivationMode, PluginAppState, PluginAppearance, PluginDiscoveryIssue, PluginManifest,
    PluginMotionMode, PluginSessionSummary, PROTOCOL_VERSION,
};
use process::{
    dispatch_shared, parse, webview_message_payload, PluginChild, RpcDispatcher, SubscribeParams,
};
use serde_json::{json, Value};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    env, fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};
use tether_core::{
    bot_tools::BotAuditEvent, RunnerAccountInfo, RunnerInfo, RuntimeEvent, TetherRuntime,
};
use thiserror::Error;
use tokio::{
    sync::{broadcast, mpsc, Mutex as AsyncMutex},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

const OUTGOING_CAPACITY: usize = 512;
const LOG_CAPACITY: usize = 200;
const LOG_MESSAGE_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginState {
    Stopped,
    Running,
    Crashed { message: String },
}

#[derive(Debug, Clone)]
pub struct PluginLog {
    pub level: String,
    pub message: String,
}

/// 每个槽位独立写时复制，读取接口仍直接借用节点。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PluginViews(BTreeMap<PluginSlot, Arc<UiNode>>);

impl std::ops::Deref for PluginViews {
    type Target = BTreeMap<PluginSlot, Arc<UiNode>>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::Index<&PluginSlot> for PluginViews {
    type Output = UiNode;

    fn index(&self, slot: &PluginSlot) -> &Self::Output {
        &self.0[slot]
    }
}

impl PluginViews {
    pub fn get(&self, slot: &PluginSlot) -> Option<&UiNode> {
        self.0.get(slot).map(Arc::as_ref)
    }

    pub fn get_mut(&mut self, slot: &PluginSlot) -> Option<&mut UiNode> {
        self.0.get_mut(slot).map(Arc::make_mut)
    }

    pub fn insert(&mut self, slot: PluginSlot, root: UiNode) -> Option<Arc<UiNode>> {
        self.0.insert(slot, Arc::new(root))
    }

    fn clear(&mut self) {
        self.0.clear();
    }
}

#[derive(Debug, Clone)]
pub struct PluginSnapshot {
    pub manifest: PluginManifest,
    pub manifest_path: PathBuf,
    pub view_context: Option<crate::FocusContext>,
    pub removable: bool,
    pub enabled: bool,
    pub state: PluginState,
    pub views: PluginViews,
    /// 仅供宿主区分槽位快照，未进入 v3 线协议。
    pub render_generations: BTreeMap<PluginSlot, u64>,
    pub status_items: Vec<StatusItem>,
    pub session_tags: BTreeMap<String, StatusItem>,
    pub session_notifications: BTreeMap<String, crate::SessionNotificationRoute>,
    pub turn_annotations: BTreeMap<(String, String), Vec<StatusItem>>,
    pub rail_badge: Option<BadgeState>,
    pub header_badges: BTreeMap<String, BadgeState>,
    pub settings_values: BTreeMap<String, Value>,
    pub logs: VecDeque<PluginLog>,
    pub pid: Option<u32>,
    pub restart_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginHostEvent {
    pub plugin_id: String,
    pub change: PluginChange,
}

#[derive(Debug, Clone)]
pub struct PluginWebViewEvent {
    pub plugin_id: String,
    pub event: String,
    pub params: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginChange {
    Removed,
    Enabled(bool),
    State(PluginState),
    Render(PluginSlot),
    ViewContext,
    StatusItems,
    SessionTags,
    SessionNotifications,
    TurnAnnotations,
    Badge,
    Settings,
    Logs,
}

#[derive(Debug, Error)]
pub enum PluginHostError {
    #[error("无法卸载插件（{0}）")]
    Uninstall(#[from] io::Error),
    #[error(transparent)]
    Settings(#[from] PluginSettingsError),
    #[error("未发现插件 {0}")]
    NotFound(String),
    #[error("插件 {0} 已停用")]
    Disabled(String),
    #[error("插件 {0} 当前未运行")]
    NotRunning(String),
    #[error("插件 {0} 的消息队列已满")]
    QueueFull(String),
    #[error("插件 {plugin_id} 启动失败（{message}）")]
    StartFailed { plugin_id: String, message: String },
    #[error("插件 {0} 的监督任务异常退出")]
    SupervisorFailed(String),
}

/// 管理已发现和用户安装的插件。
pub struct PluginHost(Arc<HostInner>);

// 进程仅弱引用宿主，避免监督任务与插件表互相持有。
#[doc(hidden)]
pub struct HostInner {
    runtime: Arc<TetherRuntime>,
    bridge: Arc<dyn HostBridge>,
    install_root: Option<PathBuf>,
    trusted_root: Option<PathBuf>,
    plugins: RwLock<BTreeMap<String, Arc<Plugin>>>,
    issues: Vec<PluginDiscoveryIssue>,
    settings: Arc<PluginSettingsStore>,
    app: Mutex<PluginAppState>,
    focus: Mutex<crate::FocusContext>,
    scope: Mutex<focus::ActiveScope>,
    workspace_grants: Mutex<BTreeMap<String, Arc<()>>>,
    motion_mode: Mutex<PluginMotionMode>,
    appearance: Mutex<Option<PluginAppearance>>,
    events: broadcast::Sender<PluginHostEvent>,
    webviews: Arc<WebViewEvents>,
}

impl std::ops::Deref for PluginHost {
    type Target = HostInner;
    fn deref(&self) -> &HostInner {
        &self.0
    }
}

impl PluginHost {
    pub fn discover(runtime: Arc<TetherRuntime>) -> io::Result<Self> {
        Self::discover_with_bridge(runtime, Arc::new(NoopHostBridge))
    }

    pub fn discover_with_bridge(
        runtime: Arc<TetherRuntime>,
        bridge: Arc<dyn HostBridge>,
    ) -> io::Result<Self> {
        if let Some(root) = env::var_os("TETHER_PLUGINS_DIR").filter(|root| !root.is_empty()) {
            return Ok(Self::discover_in_with_settings_and_bridge(
                runtime,
                [PathBuf::from(root)],
                PluginSettingsStore::default(),
                bridge,
            ));
        }
        let roots = manifest::default_roots(
            env::home_dir().as_deref(),
            &env::current_dir()?,
            env::current_exe().ok().as_deref(),
        );
        Ok(Self::discover_in_with_settings_and_bridge(
            runtime,
            roots,
            PluginSettingsStore::default(),
            bridge,
        ))
    }

    pub fn discover_in(
        runtime: Arc<TetherRuntime>,
        roots: impl IntoIterator<Item = impl AsRef<Path>>,
    ) -> Self {
        Self::discover_in_with_settings_and_bridge(
            runtime,
            roots,
            PluginSettingsStore::default(),
            Arc::new(NoopHostBridge),
        )
    }

    pub fn discover_in_with_settings(
        runtime: Arc<TetherRuntime>,
        roots: impl IntoIterator<Item = impl AsRef<Path>>,
        settings: PluginSettingsStore,
    ) -> Self {
        Self::discover_in_with_settings_and_bridge(
            runtime,
            roots,
            settings,
            Arc::new(NoopHostBridge),
        )
    }

    pub fn discover_in_with_settings_and_bridge(
        runtime: Arc<TetherRuntime>,
        roots: impl IntoIterator<Item = impl AsRef<Path>>,
        settings: PluginSettingsStore,
        bridge: Arc<dyn HostBridge>,
    ) -> Self {
        Self::discover_with_trusted_root(
            runtime,
            roots,
            settings,
            bridge,
            env::home_dir().map(|home| home.join(".config/tether/plugins")),
        )
    }

    /// 仅由宿主显式配置可信卸载目录，发现路径本身不授予删除权限。
    pub fn discover_with_trusted_root(
        runtime: Arc<TetherRuntime>,
        roots: impl IntoIterator<Item = impl AsRef<Path>>,
        settings: PluginSettingsStore,
        bridge: Arc<dyn HostBridge>,
        trusted_root: Option<PathBuf>,
    ) -> Self {
        let trusted_root = trusted_root.and_then(|path| std::path::absolute(path).ok());
        let mut roots = roots.into_iter().peekable();
        let install_root = roots.peek().map(|root| root.as_ref().to_path_buf());
        let (discovered, mut issues) = manifest::scan(roots);
        let (events, _) = broadcast::channel(512);
        let webviews = Arc::new(WebViewEvents {
            active: Mutex::default(),
            remote: Mutex::default(),
            events: broadcast::channel(OUTGOING_CAPACITY).0,
        });
        let plugins = discovered
            .into_iter()
            .map(|(id, (manifest_path, manifest))| {
                let (enabled, effective) = match settings.load(&manifest) {
                    Ok(loaded) => loaded,
                    Err(error) => {
                        issues.push(PluginDiscoveryIssue::Unavailable {
                            path: manifest_path.clone(),
                            message: error.to_string(),
                        });
                        (false, Settings::new())
                    }
                };
                let plugin = Plugin::new(
                    trusted_root.as_deref(),
                    manifest_path,
                    manifest,
                    enabled,
                    &effective,
                    &events,
                    &webviews,
                );
                (id, Arc::new(plugin))
            })
            .collect();
        let runner_ids = runtime
            .runners()
            .into_iter()
            .filter(|r| r.available)
            .map(|r| r.id)
            .collect();
        Self(Arc::new(HostInner {
            runtime,
            bridge,
            install_root,
            trusted_root,
            plugins: RwLock::new(plugins),
            issues,
            settings: Arc::new(settings),
            app: Mutex::default(),
            scope: Mutex::default(),
            workspace_grants: Mutex::default(),
            focus: Mutex::new(crate::FocusContext {
                view: "command".into(),
                runner_ids,
                ..Default::default()
            }),
            motion_mode: Mutex::default(),
            appearance: Mutex::default(),
            events,
            webviews,
        }))
    }

    pub fn install_root(&self) -> Option<&Path> {
        self.install_root.as_deref()
    }

    pub fn discovery_issues(&self) -> &[PluginDiscoveryIssue] {
        &self.issues
    }

    fn register_installed_plugin(
        &self,
        manifest_path: PathBuf,
        manifest: PluginManifest,
        effective: &Settings,
    ) {
        let id = manifest.id.clone();
        let plugin = Plugin::new(
            self.trusted_root.as_deref(),
            manifest_path,
            manifest,
            false,
            effective,
            &self.events,
            &self.webviews,
        );
        let plugin = Arc::new(plugin);
        self.plugins
            .write()
            .unwrap()
            .insert(id.clone(), plugin.clone());
        self.webviews
            .changed(&plugin.view.data.lock().unwrap().snapshot, "state");
        let _ = self.events.send(PluginHostEvent {
            plugin_id: id,
            change: PluginChange::State(PluginState::Stopped),
        });
    }

    pub fn list_plugins(&self) -> Vec<PluginSnapshot> {
        self.plugins
            .read()
            .unwrap()
            .values()
            .map(|plugin| plugin.view.snapshot())
            .collect()
    }

    pub fn snapshot(&self, plugin_id: &str) -> Option<PluginSnapshot> {
        Some(self.plugins.read().unwrap().get(plugin_id)?.view.snapshot())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PluginHostEvent> {
        self.events.subscribe()
    }

    pub fn subscribe_webview_events(&self) -> broadcast::Receiver<PluginWebViewEvent> {
        self.webviews.events.subscribe()
    }

    /// 激活唯一的插件 WebView，并恢复清单中的初始订阅。
    pub fn set_active_webview(&self, plugin_id: Option<&str>) -> Result<(), PluginHostError> {
        let Some(plugin_id) = plugin_id else {
            *self.webviews.active.lock().unwrap() = None;
            return Ok(());
        };
        let plugin = self.plugin(plugin_id)?;
        let data = plugin.view.data.lock().unwrap();
        let manifest = data.webview_manifest()?;
        *self.webviews.active.lock().unwrap() = Some(ActiveWebView {
            plugin_id: plugin_id.into(),
            topics: manifest.subscribe.iter().cloned().collect(),
        });
        Ok(())
    }

    /// 返回与子进程 host.init 相同的初始化载荷。
    pub fn webview_init_payload(&self, plugin_id: &str) -> Result<Value, RpcError> {
        let plugin = self.plugin(plugin_id).map_err(webview_rpc_error)?;
        let app = self.app.lock().unwrap();
        let data = plugin.view.data.lock().unwrap();
        let manifest = data.webview_manifest().map_err(webview_rpc_error)?;
        let (payload, _) = self
            .init_payload(manifest, &app)
            .map_err(RpcError::internal)?;
        Ok(payload)
    }

    pub async fn call_webview_rpc(
        &self,
        plugin_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        self.webview_rpc(plugin_id, method, params, None).await
    }

    async fn webview_rpc(
        &self,
        plugin_id: &str,
        method: &str,
        params: Value,
        remote: Option<&remote::Surface>,
    ) -> Result<Value, RpcError> {
        if method.starts_with("plugins.")
            || (remote.is_some() && method.starts_with("app.secrets_"))
        {
            return Err(RpcError::new("forbidden", "该方法不向此 WebView 开放"));
        }
        let plugin = self.plugin(plugin_id).map_err(webview_rpc_error)?;
        let manifest = plugin
            .view
            .data
            .lock()
            .unwrap()
            .webview_manifest()
            .map_err(webview_rpc_error)?
            .clone();
        match method {
            "runner.turn_event"
            | "mcp.register_tools"
            | "mcp.register_events"
            | "mcp.emit_event"
            | "mcp.register_resources"
            | "mcp.tool_progress"
            | "ui.set_session_notifications"
            | "ui.render"
            | "webview.grant_html_preview"
            | "webview.grant_file_url"
            | "webview.revoke_file_url"
            | "ui.render_patch" => Err(RpcError::new(
                "forbidden",
                format!("{method} 仅限插件子进程调用"),
            )),
            "events.subscribe" => {
                let SubscribeParams { topics } = parse(params)?;
                if let Some(key) = remote {
                    if let Some(active) = self
                        .webviews
                        .remote
                        .lock()
                        .unwrap()
                        .active
                        .get_mut(key)
                        .filter(|v| v.plugin_id == plugin_id)
                    {
                        active.topics = topics.clone();
                    }
                } else if let Some(active) = self
                    .webviews
                    .active
                    .lock()
                    .unwrap()
                    .as_mut()
                    .filter(|active| active.plugin_id == plugin_id)
                {
                    active.topics = topics.clone();
                }
                Ok(json!({ "topics": topics }))
            }
            "webview.post_message" => {
                let payload = webview_message_payload(params)?;
                if manifest.entry.is_none() {
                    return Err(RpcError::unavailable("插件没有子进程"));
                }
                self.ensure_started(plugin_id)
                    .await
                    .map_err(webview_rpc_error)?;
                let mut data = plugin.view.data.lock().unwrap();
                let rpc = data
                    .rpc
                    .as_ref()
                    .ok_or_else(|| RpcError::unavailable("插件子进程未运行"))?;
                if !rpc.try_notify("webview.message", json!({"payload":payload})) {
                    return Err(RpcError::unavailable("插件消息队列已满"));
                }
                data.last_action_origin = remote
                    .cloned()
                    .map(remote::ActionOrigin::Remote)
                    .unwrap_or(remote::ActionOrigin::Desktop);
                Ok(json!({ "ok": true }))
            }
            _ => {
                let mut dispatcher = self.dispatcher(manifest, plugin.view.clone());
                dispatcher.webview_origin = Some(
                    remote
                        .cloned()
                        .map(remote::ActionOrigin::Remote)
                        .unwrap_or(remote::ActionOrigin::Desktop),
                );
                dispatch_shared(&dispatcher, method, params).await
            }
        }
    }

    fn dispatcher(&self, manifest: PluginManifest, view: Arc<PluginView>) -> RpcDispatcher {
        RpcDispatcher {
            host: Arc::downgrade(&self.0),
            webview_origin: None,
            manifest: Arc::new(manifest),
            view,
            runtime: self.runtime.clone(),
            bridge: self.bridge.clone(),
            settings: self.settings.clone(),
        }
    }

    fn init_payload(
        &self,
        manifest: &PluginManifest,
        app: &PluginAppState,
    ) -> Result<(Value, Settings), String> {
        let (_, settings) = self
            .settings
            .load(manifest)
            .map_err(|error| error.to_string())?;
        let data_dir = self.settings.data_dir.join(&manifest.id);
        let cache_dir = self.settings.cache_dir.join(&manifest.id);
        for dir in [&data_dir, &cache_dir] {
            fs::create_dir_all(dir).map_err(|error| format!("无法创建插件数据目录（{error}）"))?;
        }
        let runtime = &self.runtime;
        let usages = runtime.all_session_usages();
        let sessions = runtime
            .list_sessions()
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|session| {
                let usage = usages.get(&session.id).cloned();
                PluginSessionSummary::new(session, usage)
            })
            .collect();
        let snapshot = crate::PluginSnapshotData {
            sessions,
            accounts: runtime.accounts(),
            runners: runtime.runners(),
            workspaces: runtime
                .list_workspaces()
                .map_err(|error| error.to_string())?,
            workspace_groups: runtime
                .list_workspace_groups()
                .map_err(|error| error.to_string())?,
        };
        let payload = json!({
            "protocol_version": PROTOCOL_VERSION,
            "plugin_id": manifest.id,
            "host_version": env!("CARGO_PKG_VERSION"),
            "capabilities": ["turn_stream_segment"],
            "data_dir": data_dir.to_string_lossy(),
            "cache_dir": cache_dir.to_string_lossy(),
            "app": app,
            "snapshot": snapshot,
            "settings": settings,
        });
        Ok((payload, settings))
    }

    /// 启动期一次性拉起所有已启用的 startup 插件，并注册所有已启用插件声明的 Bot。
    pub async fn start_enabled_plugins(&self) {
        let plugins: Vec<(String, Arc<Plugin>)> = self
            .plugins
            .read()
            .unwrap()
            .iter()
            .map(|(id, plugin)| (id.clone(), plugin.clone()))
            .collect();
        for (id, plugin) in plugins {
            let (enabled, activation, has_entry, bots) = {
                let data = plugin.view.data.lock().unwrap();
                (
                    data.snapshot.enabled,
                    data.snapshot.manifest.activation,
                    data.snapshot.manifest.entry.is_some(),
                    data.snapshot.manifest.bots.clone(),
                )
            };
            if !enabled {
                continue;
            }
            if has_entry && activation == ActivationMode::Startup {
                let _ = self.ensure_started(&id).await;
            }
            for bot in bots {
                let (on_connect, on_disconnect) =
                    if bot.managed {
                        let plugin_connect = plugin.clone();
                        let bot_id_c = bot.id.clone();
                        let connect: PluginBotHook =
                            Arc::new(move || {
                                let plugin = plugin_connect.clone();
                                let bot_id = bot_id_c.clone();
                                Box::pin(async move {
                                    let rpc =
                                        plugin.view.data.lock().unwrap().rpc.clone().ok_or_else(
                                            || RpcError::unavailable("Bot 插件未运行"),
                                        )?;
                                    rpc.call(
                                        "bots.connect",
                                        json!({ "bot_id": bot_id }),
                                        Duration::from_secs(15),
                                    )
                                    .await
                                })
                            });
                        let plugin_disconnect = plugin.clone();
                        let bot_id_d = bot.id.clone();
                        let disconnect: PluginBotHook =
                            Arc::new(move || {
                                let plugin = plugin_disconnect.clone();
                                let bot_id = bot_id_d.clone();
                                Box::pin(async move {
                                    let rpc =
                                        plugin.view.data.lock().unwrap().rpc.clone().ok_or_else(
                                            || RpcError::unavailable("Bot 插件未运行"),
                                        )?;
                                    rpc.call(
                                        "bots.disconnect",
                                        json!({ "bot_id": bot_id }),
                                        Duration::from_secs(15),
                                    )
                                    .await
                                })
                            });
                        (Some(connect), Some(disconnect))
                    } else {
                        (None, None)
                    };
                if let Err(error) =
                    self.bridge
                        .register_plugin_bot(&id, bot, on_connect, on_disconnect)
                {
                    plugin
                        .view
                        .log("warning", format!("注册插件 Bot 失败：{error}"));
                }
            }
        }
    }

    /// 持久化启停偏好。停用立即撤销注册，桌面通过 stop_plugin 等待子进程退出。
    pub fn set_plugin_enabled(
        &self,
        plugin_id: &str,
        enabled: bool,
    ) -> Result<(), PluginHostError> {
        let plugin = self.plugin(plugin_id)?;
        plugin.set_enabled(self, enabled, false)?;
        self.refresh_focus();
        Ok(())
    }

    /// 按需确保已启用插件处于运行态（用于 on_demand 激活）。
    pub async fn ensure_started(&self, plugin_id: &str) -> Result<(), PluginHostError> {
        self.start(plugin_id, false).await
    }

    pub async fn start_plugin(&self, plugin_id: &str) -> Result<(), PluginHostError> {
        self.start(plugin_id, true).await
    }

    async fn start(&self, plugin_id: &str, explicit: bool) -> Result<(), PluginHostError> {
        let plugin = self.plugin(plugin_id)?;
        let mut process = plugin.process.lock().await;
        if explicit {
            plugin.set_enabled(self, true, false)?;
        }
        {
            let data = plugin.view.data.lock().unwrap();
            if !data.snapshot.enabled || data.uninstalling {
                return Err(PluginHostError::Disabled(plugin_id.into()));
            }
            if data.snapshot.manifest.entry.is_none()
                || (data.active_instance.is_some()
                    && process
                        .as_ref()
                        .is_some_and(|run| !run.task.is_finished() && !run.stop.is_cancelled()))
            {
                return Ok(());
            }
        }
        if let Some(running) = process.as_mut() {
            running.stop.cancel();
            let _ = (&mut running.task).await;
            *process = None;
        }
        *process = plugin.launch(plugin_id, self)?;
        Ok(())
    }

    pub async fn stop_plugin(&self, plugin_id: &str) -> Result<(), PluginHostError> {
        let plugin = self.plugin(plugin_id)?;
        let mut process = plugin.process.lock().await;
        let saved = plugin.set_enabled(self, false, false);
        self.refresh_focus();
        plugin.stop(plugin_id, &mut process).await?;
        saved
    }

    pub async fn stop_all(&self) -> BTreeMap<String, PluginHostError> {
        let mut errors = BTreeMap::new();
        let plugins = self.plugins.read().unwrap().clone();
        for (id, plugin) in plugins {
            let mut process = plugin.process.lock().await;
            plugin.view.data.lock().unwrap().invalidate(&self.runtime);
            if let Err(error) = plugin.stop(&id, &mut process).await {
                errors.insert(id, error);
            }
        }
        self.refresh_focus();
        errors
    }

    pub fn push_app_state(&self, app: PluginAppState) {
        let mut previous = self.app.lock().unwrap();
        if *previous != app {
            self.broadcast_topic(&[], "app.changed", || json!({ "app": app }));
            *previous = app;
            drop(previous);
            self.refresh_focus();
        }
    }

    pub fn forward_update_events(&self, mut events: mpsc::UnboundedReceiver<Value>) {
        let host = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            while let Some(snapshot) = events.recv().await {
                let Some(inner) = host.upgrade() else {
                    break;
                };
                Self(inner).push_update_state(snapshot);
            }
        });
    }

    pub fn push_update_state(&self, snapshot: Value) {
        self.broadcast_topic(&["updates"], "app.update_changed", || snapshot.clone());
    }

    pub fn push_appearance(&self, appearance: PluginAppearance) {
        self.push_motion_mode(appearance.motion_mode);
        let mut previous = self.appearance.lock().unwrap();
        if previous.as_ref() != Some(&appearance) {
            self.broadcast_topic(&["appearance"], "app.appearance_changed", || {
                json!(appearance)
            });
            *previous = Some(appearance);
        }
    }

    pub fn push_motion_mode(&self, mode: PluginMotionMode) {
        let mut previous = self.motion_mode.lock().unwrap();
        if *previous != mode {
            self.broadcast_topic(
                &["motion"],
                "app.motion_changed",
                || json!({"motion_mode": mode, "reduce_motion": mode == PluginMotionMode::Crisp}),
            );
            *previous = mode;
        }
    }

    pub fn push_session_updated(&self, session: PluginSessionSummary) {
        self.broadcast_topic(
            &["sessions"],
            "core.session_updated",
            || json!({ "session": session }),
        );
    }

    pub fn push_account_updated(&self, account: RunnerAccountInfo) {
        self.broadcast_topic(
            &["accounts"],
            "core.account_updated",
            || json!({ "account": account }),
        );
    }

    pub fn push_runners_updated(&self, runners: Vec<RunnerInfo>) {
        self.refresh_focus();
        self.broadcast_topic(
            &["runners"],
            "core.runners_updated",
            || json!({ "runners": runners }),
        );
    }

    pub fn push_bot_status(&self, status: Value) {
        self.broadcast_topic(
            &["bots"],
            "bots.status_changed",
            || json!({ "status": status }),
        );
    }

    pub fn push_bot_audit(&self, audit: BotAuditEvent) {
        self.broadcast_topic(
            &["mcp_audit"],
            "bots.mcp_audit",
            || json!({ "audit": audit }),
        );
    }

    fn has_topic_subscriber(&self, topic: &str) -> bool {
        let remote = self
            .webviews
            .remote
            .lock()
            .unwrap()
            .active
            .values()
            .any(|v| subscribes_any(&v.topics, &[topic]));
        remote
            || (self.webviews.events.receiver_count() > 0
                && self
                    .webviews
                    .active
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|active| subscribes_any(&active.topics, &[topic])))
            || self.plugins.read().unwrap().values().any(|plugin| {
                let data = plugin.view.data.lock().unwrap();
                data.rpc.as_ref().is_some_and(|rpc| rpc.is_alive())
                    && subscribes_any(&data.topics, &[topic])
            })
    }

    fn broadcast_topic(&self, topics: &[&str], event: &str, params: impl Fn() -> Value) {
        let serialized = OnceCell::new();
        let payload = || serialized.get_or_init(&params).clone();
        self.webviews.notify(None, topics, event, payload);
        for plugin in self.plugins.read().unwrap().values() {
            let data = plugin.view.data.lock().unwrap();
            if let Some(rpc) = data.rpc.as_ref().filter(|rpc| rpc.is_alive()) {
                if subscribes_any(&data.topics, topics) {
                    rpc.try_notify(event, payload());
                }
            }
        }
    }

    fn notify_plugin(&self, data: &PluginData, event: &str, params: impl Fn() -> Value) {
        let serialized = OnceCell::new();
        let payload = || serialized.get_or_init(&params).clone();
        self.webviews
            .notify(Some(&data.snapshot.manifest.id), &[], event, payload);
        if let Some(rpc) = &data.rpc {
            rpc.try_notify(event, payload());
        }
    }

    pub fn push_runtime_event(&self, event: RuntimeEvent) {
        match event {
            RuntimeEvent::SessionUpserted(session) => {
                if !self.has_topic_subscriber("sessions") {
                    return;
                }
                let usage = self.runtime.session_usage(&session.id);
                self.push_session_updated(PluginSessionSummary::new(session, usage));
            }
            // SessionUpserted 已通过 core.session_updated 发布 unread。
            RuntimeEvent::SessionUnreadUpdated { .. } => {}
            RuntimeEvent::SessionDeleted(session_id) => {
                self.prune_focus(Some(&session_id), None);
                self.broadcast_topic(
                    &["sessions"],
                    "core.session_deleted",
                    || json!({ "session_id": session_id }),
                );
            }
            RuntimeEvent::UsageUpdated { session_id, usage } => {
                self.broadcast_topic(
                    &["usage"],
                    "core.usage_updated",
                    || json!({ "session_id": session_id, "usage": usage }),
                );
                if !self.has_topic_subscriber("sessions") {
                    return;
                }
                if let Ok(Some(session)) = self.runtime.get_session(&session_id) {
                    self.push_session_updated(PluginSessionSummary::new(session, Some(usage)));
                }
            }
            RuntimeEvent::AccountUpdated(account) => self.push_account_updated(account),
            RuntimeEvent::RunnerListUpdated(runners) => self.push_runners_updated(runners),
            RuntimeEvent::WorkspaceChanged => {
                let Ok(workspaces) = self.runtime.list_workspaces() else {
                    return;
                };
                self.workspace_grants
                    .lock()
                    .unwrap()
                    .retain(|id, _| workspaces.iter().any(|w| &w.id == id));
                self.prune_focus(None, Some(&workspaces));
                if !self.has_topic_subscriber("workspaces") {
                    return;
                }
                let workspace_groups = self.runtime.list_workspace_groups().unwrap_or_default();
                self.broadcast_topic(
                    &["workspaces"],
                    "core.workspace_changed",
                    || json!({ "workspaces": workspaces, "workspace_groups": workspace_groups }),
                );
            }
            RuntimeEvent::SessionActivity {
                session_id,
                request_id,
            } => {
                self.broadcast_topic(
                    &["session_events"],
                    "core.session_activity",
                    || json!({ "session_id": session_id, "request_id": request_id }),
                );
            }
            // 只推送内核已规范化、已落盘的快照；不得附加 Runner 原包、环境或凭据。
            RuntimeEvent::SessionEventAppended(event) => {
                self.broadcast_topic(
                    &["session_events"],
                    "core.session_event",
                    || json!({ "event": event }),
                );
            }
            RuntimeEvent::QueueUpdated { session_id, queued } => {
                self.broadcast_topic(
                    &["queues"],
                    "core.queue_updated",
                    || json!({ "session_id": session_id, "queued": queued }),
                );
            }
            RuntimeEvent::QueueStartFailed {
                session_id,
                message,
            } => {
                self.broadcast_topic(
                    &["queues"],
                    "core.queue_start_failed",
                    || json!({ "session_id": session_id, "message": message }),
                );
            }
            RuntimeEvent::QuestionUpdated {
                session_id,
                question,
            } => {
                self.broadcast_topic(
                    &["controls"],
                    "core.question_updated",
                    || json!({ "session_id": session_id, "question": question }),
                );
            }
            RuntimeEvent::ApprovalUpdated {
                session_id,
                approval,
            } => {
                self.broadcast_topic(
                    &["controls"],
                    "core.approval_updated",
                    || json!({ "session_id": session_id, "approval": approval }),
                );
            }
            RuntimeEvent::PermissionModeUpdated { mode } => {
                self.broadcast_topic(
                    &["controls"],
                    "core.permission_mode_updated",
                    || json!({ "mode": mode }),
                );
            }
            RuntimeEvent::TitleGenerationConfigUpdated { config } => {
                self.broadcast_topic(
                    &["controls"],
                    "core.title_generation_config_updated",
                    || json!(config),
                );
            }
            RuntimeEvent::RequestPersistenceFailed {
                session_id,
                request_id,
                message,
            } => {
                self.broadcast_topic(&["sessions"], "core.request_persistence_failed", || {
                    json!({
                        "session_id": session_id,
                        "request_id": request_id,
                        "message": message,
                    })
                });
            }
        }
    }

    /// 桌面形态按入口通知，独立于跨视口聚合的槽位可见性。
    pub fn surface_changed(
        &self,
        plugin_id: &str,
        entry_id: &str,
        mode: crate::SurfaceMode,
        visible: bool,
    ) {
        let Ok(plugin) = self.plugin(plugin_id) else {
            return;
        };
        let params = json!({"entry_id": entry_id, "mode":mode, "visible":visible});
        self.webviews
            .notify_desktop(Some(plugin_id), &[], "ui.surface_changed", || {
                params.clone()
            });
        if let Some(rpc) = &plugin.view.data.lock().unwrap().rpc {
            rpc.try_notify("ui.surface_changed", params);
        };
    }

    pub fn set_slot_visible(
        &self,
        plugin_id: &str,
        slot: PluginSlot,
        visible: bool,
    ) -> Result<(), PluginHostError> {
        let plugin = self.plugin(plugin_id)?;
        let mut data = plugin.view.data.lock().unwrap();
        self.update_visibility(&mut data, slot, |owners| {
            if visible {
                owners.insert("desktop".into());
            } else {
                owners.remove("desktop");
            }
        });
        Ok(())
    }

    pub async fn render_rich_block(
        &self,
        plugin_id: &str,
        language: &str,
        code: &str,
    ) -> Result<RichBlockOutput, String> {
        self.ensure_started(plugin_id)
            .await
            .map_err(|error| error.to_string())?;
        let plugin = self.plugin(plugin_id).map_err(|error| error.to_string())?;
        let rpc = plugin
            .view
            .data
            .lock()
            .unwrap()
            .rpc
            .clone()
            .ok_or_else(|| format!("插件 {plugin_id} 未运行"))?;
        let value = rpc
            .call(
                "ui.render_block",
                json!({ "language": language, "code": code }),
                Duration::from_secs(3),
            )
            .await
            .map_err(|error| error.message)?;
        serde_json::from_value(value).map_err(|error| format!("插件返回的富内容块无效：{error}"))
    }

    pub async fn open_file(&self, path: &Path, anchor: Option<&str>) -> bool {
        self.open_file_with_context(path, anchor, None, None).await
    }

    pub async fn open_file_with_context(
        &self,
        path: &Path,
        anchor: Option<&str>,
        context: Option<crate::FileContext>,
        presentation: Option<crate::FilePresentation>,
    ) -> bool {
        self.open_file_routed(path, anchor, context, |_| presentation)
            .await
    }

    /// 选定实际处理器后再确定展示位置，避免桌面重复执行扩展名匹配。
    pub async fn open_file_routed(
        &self,
        path: &Path,
        anchor: Option<&str>,
        context: Option<crate::FileContext>,
        presentation_for: impl FnOnce(&str) -> Option<crate::FilePresentation>,
    ) -> bool {
        if !path.is_absolute() || !path.is_file() {
            return false;
        }
        let Some(filename) = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_ascii_lowercase)
        else {
            return false;
        };
        let handler = [false, true].into_iter().find_map(|fallback| {
            self.plugins.read().unwrap().values().find_map(|plugin| {
                let data = plugin.view.data.lock().unwrap();
                let manifest = &data.snapshot.manifest;
                data.snapshot.enabled.then_some(())?;
                let handler = manifest.file_handlers.iter().find(|handler| {
                    handler.extensions.iter().any(|extension| {
                        if fallback {
                            return extension == "*";
                        }
                        extension != "*"
                            && filename
                                .strip_suffix(&extension.to_ascii_lowercase())
                                .is_some_and(|prefix| prefix.ends_with('.') && prefix.len() > 1)
                    })
                })?;
                Some((manifest.id.clone(), handler.id.clone()))
            })
        });
        let Some((plugin_id, handler_id)) = handler else {
            return false;
        };
        if self.ensure_started(&plugin_id).await.is_err() {
            return false;
        }
        let Ok(plugin) = self.plugin(&plugin_id) else {
            return false;
        };
        let Ok(real) = path.canonicalize() else {
            return false;
        };
        let rpc = {
            let mut data = plugin.view.data.lock().unwrap();
            let Some(rpc) = data.rpc.clone() else {
                return false;
            };
            // 会话文件由桌面交付，后续槽位请求不能继承上一次手机操作的来源。
            data.last_action_origin = remote::ActionOrigin::Desktop;
            data.opened_files.retain(|p| p != &real);
            data.opened_files.push_back(real);
            if data.opened_files.len() > 256 {
                data.opened_files.pop_front();
            }
            rpc
        };
        #[derive(serde::Deserialize)]
        struct OpenFileResult {
            handled: bool,
        }
        let mut params = json!({ "handler_id": handler_id, "path": path, "anchor": anchor });
        if let Some(context) = context {
            params["context"] = json!(context);
        }
        if let Some(presentation) = presentation_for(&plugin_id) {
            params["presentation"] = json!(presentation);
        }
        rpc.call("ui.open_file", params, Duration::from_secs(3))
            .await
            .ok()
            .and_then(|value| serde_json::from_value::<OpenFileResult>(value).ok())
            .is_some_and(|result| result.handled)
    }

    pub fn save_plugin_settings(
        &self,
        plugin_id: &str,
        values: BTreeMap<String, Value>,
    ) -> Result<(), PluginHostError> {
        self.update_settings(plugin_id, values, None)
    }

    pub fn clear_plugin_setting(&self, plugin_id: &str, key: &str) -> Result<(), PluginHostError> {
        self.update_settings(plugin_id, Settings::new(), Some(key))
    }

    fn update_settings(
        &self,
        plugin_id: &str,
        values: Settings,
        clear: Option<&str>,
    ) -> Result<(), PluginHostError> {
        let plugin = self.plugin(plugin_id)?;
        let mut data = plugin.view.data.lock().unwrap();
        if data.uninstalling {
            return Err(PluginHostError::Disabled(plugin_id.into()));
        }
        let manifest = &data.snapshot.manifest;
        let settings = self
            .settings
            .update(manifest, &self.runtime, values, clear)?;
        let visible = visible_settings(manifest, &settings);
        let payload = json!({"settings":settings});
        if let Some(rpc) = &data.rpc {
            rpc.try_notify("settings.updated", payload.clone());
        }
        self.webviews
            .notify_desktop(Some(plugin_id), &[], "settings.updated", || payload.clone());
        self.webviews
            .notify_remote(Some(plugin_id), &[], "settings.updated", &|| {
                remote::redact(payload.clone(), manifest)
            });
        data.snapshot.settings_values = visible;
        let _ = self.events.send(PluginHostEvent {
            plugin_id: plugin_id.into(),
            change: PluginChange::Settings,
        });
        Ok(())
    }

    /// 仅供桌面宿主派发动作。source 描述控件，不决定设备来源。
    pub async fn dispatch_action_from(
        &self,
        plugin_id: &str,
        action_id: impl Into<String>,
        payload: Value,
        source: impl Into<String>,
        slot: Option<PluginSlot>,
    ) -> Result<(), PluginHostError> {
        self.dispatch_action(
            plugin_id,
            action_id.into(),
            payload,
            source.into(),
            slot,
            None,
        )
        .await
    }

    async fn dispatch_action(
        &self,
        plugin_id: &str,
        action_id: String,
        mut payload: Value,
        source: String,
        slot: Option<PluginSlot>,
        surface: Option<remote::Surface>,
    ) -> Result<(), PluginHostError> {
        // 从本次派发的可信视口生成事件和回程路由，不读取客户端声明或上一次动作。
        let (origin, route) = match surface {
            Some(key) => {
                if let Some(claim) = payload.get_mut("origin") {
                    *claim = json!("remote");
                }
                ("remote", remote::ActionOrigin::Remote(key))
            }
            None => ("desktop", remote::ActionOrigin::Desktop),
        };
        let mut params =
            json!({"action_id":action_id, "source":source, "slot":slot, "origin":origin});
        params["payload"] = payload;
        self.ensure_started(plugin_id).await?;
        let plugin = self.plugin(plugin_id)?;
        let mut data = plugin.view.data.lock().unwrap();
        let rpc = data
            .rpc
            .as_ref()
            .ok_or_else(|| PluginHostError::NotRunning(plugin_id.into()))?;
        if !rpc.try_notify("ui.action", params) {
            return Err(PluginHostError::QueueFull(plugin_id.into()));
        }
        data.last_action_origin = route;
        Ok(())
    }

    fn plugin(&self, plugin_id: &str) -> Result<Arc<Plugin>, PluginHostError> {
        self.plugins
            .read()
            .unwrap()
            .get(plugin_id)
            .cloned()
            .ok_or_else(|| PluginHostError::NotFound(plugin_id.into()))
    }
}

struct Plugin {
    removable_root: Option<PathBuf>,
    process: AsyncMutex<Option<RunningPlugin>>,
    view: Arc<PluginView>,
}

impl Plugin {
    fn new(
        trusted_root: Option<&Path>,
        manifest_path: PathBuf,
        manifest: PluginManifest,
        enabled: bool,
        effective: &Settings,
        events: &broadcast::Sender<PluginHostEvent>,
        webviews: &Arc<WebViewEvents>,
    ) -> Self {
        let removable_root =
            trusted_root.and_then(|root| install::verified_root(root, &manifest_path).ok());
        let removable = removable_root.is_some();
        let settings_values = visible_settings(&manifest, effective);
        let topics: BTreeSet<String> = manifest.subscribe.iter().cloned().collect();
        Self {
            removable_root,
            process: AsyncMutex::new(None),
            view: Arc::new(PluginView {
                events: events.clone(),
                webviews: webviews.clone(),
                data: Mutex::new(PluginData {
                    snapshot: PluginSnapshot {
                        removable,
                        manifest,
                        manifest_path,
                        view_context: None,
                        enabled,
                        state: PluginState::Stopped,
                        views: PluginViews::default(),
                        render_generations: BTreeMap::new(),
                        status_items: Vec::new(),
                        session_tags: BTreeMap::new(),
                        session_notifications: BTreeMap::new(),
                        turn_annotations: BTreeMap::new(),
                        rail_badge: None,
                        header_badges: BTreeMap::new(),
                        settings_values,
                        logs: VecDeque::new(),
                        pid: None,
                        restart_count: 0,
                    },
                    rpc: None,
                    view_scope: None,
                    opened_files: VecDeque::new(),
                    started: false,
                    uninstalling: false,
                    active_instance: None,
                    runners: None,
                    topics,
                    slot_visibility: BTreeMap::new(),
                    last_action_origin: Default::default(),
                }),
            }),
        }
    }

    fn set_enabled(
        &self,
        host: &PluginHost,
        enabled: bool,
        uninstalling: bool,
    ) -> Result<(), PluginHostError> {
        let mut data = self.view.data.lock().unwrap();
        if data.uninstalling {
            return Err(PluginHostError::Disabled(data.snapshot.manifest.id.clone()));
        }
        if !enabled {
            data.invalidate(&host.runtime);
            host.runtime
                .bot_tools
                .clear_plugin(&data.snapshot.manifest.id);
        }
        if data.snapshot.enabled != enabled {
            let plugin_id = &data.snapshot.manifest.id;
            let saved = host.settings.set_enabled(plugin_id, enabled);
            if enabled {
                if let Err(error) = saved {
                    return Err(error.into());
                }
            }
            if !enabled {
                let mut active = host.webviews.active.lock().unwrap();
                if active
                    .as_ref()
                    .is_some_and(|active| active.plugin_id == *plugin_id)
                {
                    *active = None;
                }
            }
            if !enabled {
                data.opened_files.clear();
                data.snapshot.view_context = None;
                data.view_scope = None;
            }
            data.snapshot.enabled = enabled;
            if !enabled {
                host.webviews
                    .remote
                    .lock()
                    .unwrap()
                    .active
                    .retain(|_, v| v.plugin_id != data.snapshot.manifest.id);
            }
            host.webviews.changed(&data.snapshot, "enabled");
            let _ = self.view.events.send(PluginHostEvent {
                plugin_id: data.snapshot.manifest.id.clone(),
                change: PluginChange::Enabled(enabled),
            });
            saved?;
        }
        data.uninstalling = uninstalling;
        Ok(())
    }

    fn launch(
        &self,
        plugin_id: &str,
        host: &PluginHost,
    ) -> Result<Option<RunningPlugin>, PluginHostError> {
        let app = host.app.lock().unwrap();
        let mut data = self.view.data.lock().unwrap();
        if !data.snapshot.enabled || data.uninstalling {
            return Err(PluginHostError::Disabled(plugin_id.into()));
        }
        let path = &data.snapshot.manifest_path;
        let launch = || -> Result<_, String> {
            let (manifest, argv) =
                manifest::read_manifest(path).map_err(|error| error.to_string())?;
            if manifest.id != plugin_id {
                return Err("清单 id 已变更".into());
            }
            let Some(argv) = argv else {
                return Ok(None);
            };
            let (payload, settings) = host.init_payload(&manifest, &app)?;
            let init = RpcFrame::event("host.init", payload);
            let child = PluginChild::spawn(path, &argv)
                .map_err(|error| format!("无法创建子进程（{error}）"))?;
            Ok(Some((manifest, init, settings, child)))
        };
        let launched = match launch() {
            Ok(Some(launched)) => launched,
            Ok(None) => return Ok(None),
            Err(message) => {
                let message = format!("{}：{message}", path.display());
                drop(data);
                self.view.finish(PluginState::Crashed {
                    message: message.clone(),
                });
                return Err(PluginHostError::StartFailed {
                    plugin_id: plugin_id.into(),
                    message,
                });
            }
        };
        let (manifest, mut init, settings, child) = launched;
        let (sender, receiver) = mpsc::channel(OUTGOING_CAPACITY);
        let stop = CancellationToken::new();
        let rpc = Arc::new(RpcClient::new(sender, &stop));
        if data.started {
            data.snapshot.restart_count += 1;
            data.snapshot.view_context = None;
            data.view_scope = None;
        }
        static NEXT_INSTANCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let instance_id = NEXT_INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        data.active_instance = Some(instance_id);
        data.started = true;
        data.opened_files.clear();
        data.rpc = Some(rpc.clone());
        data.topics = manifest.subscribe.iter().cloned().collect();
        data.snapshot.settings_values = visible_settings(&manifest, &settings);
        data.snapshot.manifest = manifest.clone();
        data.snapshot.state = PluginState::Running;
        data.snapshot.pid = Some(child.pid());
        data.snapshot.views.clear();
        data.snapshot.status_items.clear();
        data.snapshot.session_tags.clear();
        data.snapshot.session_notifications.clear();
        data.snapshot.turn_annotations.clear();
        data.snapshot.rail_badge = None;
        data.snapshot.header_badges.clear();
        for (&slot, owners) in &data.slot_visibility {
            if !owners.is_empty() && manifest.slots.contains(&slot) {
                rpc.try_notify("ui.slot_state", json!({ "slot": slot, "visible": true }));
            }
        }
        let runners = Arc::new(crate::runner::RegisteredRunners::new(
            host.runtime.clone(),
            &manifest,
            rpc.clone(),
        ));
        data.runners = Some(runners.clone());
        host.webviews.subscribe_remote(&data);
        host.webviews.changed(&data.snapshot, "state");
        drop(data);
        let _ = self.view.events.send(PluginHostEvent {
            plugin_id: plugin_id.into(),
            change: PluginChange::State(PluginState::Running),
        });
        if !manifest.runners.is_empty() {
            if let RpcFrame::Event { params, .. } = &mut init {
                if let Some(snapshot) = params.get_mut("snapshot") {
                    snapshot["runners"] =
                        serde_json::to_value(host.runtime.runners()).unwrap_or(Value::Null);
                    snapshot["accounts"] =
                        serde_json::to_value(host.runtime.accounts()).unwrap_or(Value::Null);
                }
            }
        }
        let default_targets = manifest
            .mcp
            .as_ref()
            .map(|mcp| mcp.targets.clone())
            .unwrap_or_default();
        let mcp = Arc::new(crate::mcp::RegisteredMcp::new(
            instance_id,
            self.view.clone(),
            manifest.id.clone(),
            default_targets,
            host.runtime.bot_tools.clone(),
            rpc.clone(),
        ));
        let task = tokio::spawn(child.supervise(
            host.dispatcher(manifest, self.view.clone()),
            (init, receiver, rpc, runners, mcp),
            stop.clone(),
        ));
        Ok(Some(RunningPlugin { stop, task }))
    }

    async fn stop(
        &self,
        plugin_id: &str,
        process: &mut Option<RunningPlugin>,
    ) -> Result<(), PluginHostError> {
        if let Some(running) = process.as_mut() {
            running.stop.cancel();
            let result = (&mut running.task).await;
            *process = None;
            if result.is_err() {
                let error = PluginHostError::SupervisorFailed(plugin_id.into());
                self.view.finish(PluginState::Crashed {
                    message: error.to_string(),
                });
                return Err(error);
            }
        }
        let needs_cleanup = {
            let data = self.view.data.lock().unwrap();
            data.snapshot.state != PluginState::Stopped || data.snapshot.view_context.is_some()
        };
        if needs_cleanup {
            self.view.finish(PluginState::Stopped);
        }
        Ok(())
    }
}

struct RunningPlugin {
    stop: CancellationToken,
    task: JoinHandle<()>,
}

impl Drop for RunningPlugin {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

pub(super) struct PluginView {
    webviews: Arc<WebViewEvents>,
    pub(super) data: Mutex<PluginData>,
    events: broadcast::Sender<PluginHostEvent>,
}

pub(super) struct PluginData {
    pub(super) snapshot: PluginSnapshot,
    pub(super) rpc: Option<Arc<RpcClient>>,
    view_scope: Option<focus::ViewScope>,
    pub(super) opened_files: VecDeque<PathBuf>,
    started: bool,
    uninstalling: bool,
    pub(super) active_instance: Option<u64>,
    runners: Option<Arc<crate::runner::RegisteredRunners>>,
    pub(super) topics: BTreeSet<String>,
    last_action_origin: remote::ActionOrigin,
    pub(super) slot_visibility: BTreeMap<PluginSlot, BTreeSet<String>>,
}

impl PluginData {
    fn invalidate(&mut self, runtime: &TetherRuntime) {
        if let Some(instance_id) = self.active_instance.take() {
            runtime
                .bot_tools
                .clear_for_instance(&self.snapshot.manifest.id, instance_id);
        }
        if let Some(rpc) = &self.rpc {
            rpc.close();
        }
        if let Some(runners) = self.runners.take() {
            runners.unregister();
        }
    }

    fn webview_manifest(&self) -> Result<&PluginManifest, PluginHostError> {
        let manifest = &self.snapshot.manifest;
        if !self.snapshot.enabled {
            return Err(PluginHostError::Disabled(manifest.id.clone()));
        }
        if manifest.webview.is_none() {
            return Err(PluginHostError::NotFound(format!(
                "{} 的 WebView",
                manifest.id
            )));
        }
        Ok(manifest)
    }
}

fn webview_rpc_error(error: PluginHostError) -> RpcError {
    match error {
        PluginHostError::NotFound(_) => RpcError::not_found(error.to_string()),
        PluginHostError::Disabled(_) => RpcError::unavailable(error.to_string()),
        _ => RpcError::internal(error.to_string()),
    }
}

struct ActiveWebView {
    plugin_id: String,
    topics: BTreeSet<String>,
}

struct WebViewEvents {
    remote: Mutex<remote::RemoteViews>,
    active: Mutex<Option<ActiveWebView>>,
    events: broadcast::Sender<PluginWebViewEvent>,
}

impl WebViewEvents {
    fn notify(
        &self,
        plugin_id: Option<&str>,
        topics: &[&str],
        event: &str,
        params: impl Fn() -> Value,
    ) -> bool {
        let delivered = self.notify_remote(plugin_id, topics, event, &params);
        self.notify_desktop(plugin_id, topics, event, params) || delivered
    }
    fn notify_desktop(
        &self,
        plugin_id: Option<&str>,
        topics: &[&str],
        event: &str,
        params: impl Fn() -> Value,
    ) -> bool {
        let active = self.active.lock().unwrap();
        let Some(active) = active.as_ref().filter(|active| {
            plugin_id.is_none_or(|id| active.plugin_id == id)
                && subscribes_any(&active.topics, topics)
        }) else {
            return false;
        };
        if self.events.receiver_count() > 0 {
            let _ = self.events.send(PluginWebViewEvent {
                plugin_id: active.plugin_id.clone(),
                event: event.into(),
                params: params(),
            });
        }
        true
    }
}

fn subscribes_any(subscriptions: &BTreeSet<String>, topics: &[&str]) -> bool {
    topics.is_empty()
        || topics.iter().any(|topic| {
            subscriptions.contains(*topic)
                || (!matches!(
                    *topic,
                    "motion" | "appearance" | "plugins" | "focus" | "view_scope" | "updates"
                ) && subscriptions.contains("*"))
        })
}

impl PluginView {
    fn snapshot(&self) -> PluginSnapshot {
        self.data.lock().unwrap().snapshot.clone()
    }

    pub(super) fn update(&self, change: PluginChange, update: impl FnOnce(&mut PluginData)) {
        self.try_update(change, |data| {
            update(data);
            Ok(())
        })
        .expect("无条件更新");
    }
    fn try_update(
        &self,
        change: PluginChange,
        update: impl FnOnce(&mut PluginData) -> Result<(), RpcError>,
    ) -> Result<(), RpcError> {
        let mut data = self.data.lock().unwrap();
        update(&mut data)?;
        match change {
            PluginChange::StatusItems => self.webviews.changed(&data.snapshot, "status_items"),
            PluginChange::SessionTags => self.webviews.changed(&data.snapshot, "session_tags"),
            PluginChange::Badge => self.webviews.changed(&data.snapshot, "badge"),
            PluginChange::State(_) => self.webviews.changed(&data.snapshot, "state"),
            _ => {}
        }
        let _ = self.events.send(PluginHostEvent {
            plugin_id: data.snapshot.manifest.id.clone(),
            change,
        });
        Ok(())
    }

    pub(super) fn log(&self, level: impl Into<String>, message: impl Into<String>) {
        let mut level = level.into();
        level.truncate(level.floor_char_boundary(32));
        let mut message = message.into();
        message.truncate(message.floor_char_boundary(LOG_MESSAGE_BYTES));
        self.update(PluginChange::Logs, |data| {
            if data.snapshot.logs.len() == LOG_CAPACITY {
                data.snapshot.logs.pop_front();
            }
            data.snapshot.logs.push_back(PluginLog { level, message });
        });
    }

    fn finish(&self, state: PluginState) {
        self.update(PluginChange::State(state.clone()), |data| {
            data.active_instance = None;
            data.runners = None;
            if let Some(rpc) = data.rpc.take() {
                rpc.close();
            }
            data.last_action_origin = remote::ActionOrigin::Unknown;
            data.opened_files.clear();
            data.snapshot.view_context = None;
            data.view_scope = None;
            data.snapshot.state = state;
            data.snapshot.pid = None;
            data.snapshot.views.clear();
            data.snapshot.status_items.clear();
            data.snapshot.session_tags.clear();
            data.snapshot.session_notifications.clear();
            data.snapshot.turn_annotations.clear();
            data.snapshot.rail_badge = None;
            data.snapshot.header_badges.clear();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mcp::RegisteredMcp, settings::MemorySecretStore};
    use tether_core::{bot_tools::ToolTarget, SqliteStore};

    #[test]
    fn init_advertises_segmented_turn_streams_and_accepts_legacy_frames() {
        let temp = tempfile::tempdir().unwrap();
        let host = PluginHost::discover_in_with_settings(
            Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap()),
            [temp.path()],
            PluginSettingsStore::new(
                temp.path().join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
        );
        let manifest = serde_json::from_value(json!({
            "protocol_version":3,"id":"probe","name":"probe","version":"1"
        }))
        .unwrap();
        let (payload, _) = host
            .init_payload(&manifest, &PluginAppState::default())
            .unwrap();
        assert_eq!(payload["capabilities"], json!(["turn_stream_segment"]));
        let mut frame = serde_json::to_value(RpcFrame::event("host.init", payload)).unwrap();
        let schema = serde_json::from_str(include_str!(
            "../../../schemas/plugin-protocol-v3.schema.json"
        ))
        .unwrap();
        let validator = jsonschema::draft202012::new(&schema).unwrap();
        validator.validate(&frame).unwrap();
        frame["params"]
            .as_object_mut()
            .unwrap()
            .remove("capabilities");
        validator.validate(&frame).unwrap();
        frame["params"]["capabilities"] = json!([42]);
        assert!(!validator.is_valid(&frame));
    }

    #[tokio::test]
    async fn disabled_and_stale_instances_cannot_register_or_clear_a_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("probe");
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("plugin.toml"),
            r#"
protocol_version=3
id="probe"
name="probe"
version="1"
entry="python3 main.py"
activation="on_demand"
slots=[]
"#,
        )
        .unwrap();
        fs::write(
            dir.join("main.py"),
            "import sys\nfor line in sys.stdin:\n if 'host.shutdown' in line: break\n",
        )
        .unwrap();
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let host = PluginHost::discover_in_with_settings(
            runtime.clone(),
            [temp.path()],
            PluginSettingsStore::new(
                temp.path().join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
        );
        let plugin = host.plugin("probe").unwrap();
        let lock = plugin.process.lock().await;
        let pending = host.ensure_started("probe");
        tokio::pin!(pending);
        tokio::select! { biased;
            _=&mut pending=>panic!("按需启动必须先取得生命周期锁"),
            _=tokio::task::yield_now()=>{}
        }
        host.set_plugin_enabled("probe", false).unwrap();
        drop(lock);
        assert!(matches!(pending.await, Err(PluginHostError::Disabled(_))));
        assert!(!host.snapshot("probe").unwrap().enabled);
        let registrar = || {
            let data = plugin.view.data.lock().unwrap();
            RegisteredMcp::new(
                data.active_instance.unwrap(),
                plugin.view.clone(),
                "probe".into(),
                vec![],
                runtime.bot_tools.clone(),
                data.rpc.clone().unwrap(),
            )
        };
        let tools = || {
            serde_json::from_value(
                json!([{"name":"echo","description":"echo","input_schema":{"type":"object"}}]),
            )
            .unwrap()
        };
        let resources =
            || serde_json::from_value(json!([{"name":"status","uri":"test://status"}])).unwrap();
        host.start_plugin("probe").await.unwrap();
        let old = registrar();
        old.replace_tools(tools()).unwrap();
        old.replace_resources(resources()).unwrap();
        let events = || {
            serde_json::from_value(json!([{"name":"done","description":"完成","input_schema":{"type":"object"},"payload_schema":{"type":"object","required":["tag"]}}])).unwrap()
        };
        let mut rx = runtime.bot_tools.subscribe_events();
        old.replace_events(events()).unwrap();
        let payload = || serde_json::from_value(json!({"tag":"ok"})).unwrap();
        assert!(old
            .emit_event("done", None, None, Default::default())
            .is_err());
        assert!(old
            .emit_event("done", Some("bad\nid".into()), None, payload())
            .is_err());
        let id = old.emit_event("done", None, Some(42), payload()).unwrap();
        assert!(id.starts_with("evt_"));
        let sent = rx.try_recv().unwrap();
        assert_eq!(sent.name, "probe.done");
        assert_eq!(sent.event_id, id);
        assert_eq!(sent.timestamp_ms, 42);
        let cached = runtime.bot_tools.get("probe.echo").unwrap();
        host.set_plugin_enabled("probe", false).unwrap();
        assert!(host.ensure_started("probe").await.is_err());
        assert!(old.replace_tools(tools()).is_err());
        assert!(old.replace_resources(resources()).is_err());
        assert!((cached.call)("bot".into(), Default::default())
            .await
            .is_err());
        host.start_plugin("probe").await.unwrap();
        let current = registrar();
        current.replace_tools(tools()).unwrap();
        current.replace_resources(resources()).unwrap();
        current.replace_events(events()).unwrap();
        assert!(old.emit_event("done", None, None, payload()).is_err());
        assert!(old.replace_events(vec![]).is_err());
        assert!(old.replace_tools(vec![]).is_err());
        drop(old);
        assert!(runtime.bot_tools.get("probe.echo").is_some());
        assert!(runtime
            .bot_tools
            .get_resource_for(ToolTarget::Bots, "test://status")
            .is_some());
        host.stop_plugin("probe").await.unwrap();
        assert!(runtime.bot_tools.list().is_empty());
        assert!(runtime
            .bot_tools
            .list_resources_for(ToolTarget::Bots)
            .is_empty());
    }
}
