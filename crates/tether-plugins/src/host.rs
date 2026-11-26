mod process;

use crate::{
    manifest,
    settings::{visible_settings, PluginSettingsError, PluginSettingsStore, Settings},
    HostToPlugin, PluginAppState, PluginDiscoveryIssue, PluginManifest, PluginPermission,
    PluginSessionSummary, PluginSlot, PluginSnapshotData, PluginUiEffect, StatusItem, UiNode,
    PROTOCOL_VERSION,
};
use process::PluginChild;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    env, fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tether_core::{
    RunnerAccountInfo, RunnerInfo, RuntimeEvent, SessionEvent, SessionEventKind, TetherRuntime,
};
use thiserror::Error;
use tokio::{
    sync::{broadcast, mpsc, Mutex as AsyncMutex},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

const OUTGOING_CAPACITY: usize = 256;
const LOG_CAPACITY: usize = 100;
const LOG_MESSAGE_BYTES: usize = 2048;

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

#[derive(Debug, Clone)]
pub struct PluginSnapshot {
    pub manifest: PluginManifest,
    pub manifest_path: PathBuf,
    pub state: PluginState,
    pub views: BTreeMap<PluginSlot, UiNode>,
    pub status_items: Vec<StatusItem>,
    pub settings_values: BTreeMap<String, Value>,
    pub logs: VecDeque<PluginLog>,
    pub pid: Option<u32>,
    /// 首次启动为 0，之后每次成功创建进程递增。
    pub restart_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginHostEvent {
    pub plugin_id: String,
    pub change: PluginChange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginChange {
    State(PluginState),
    Render(PluginSlot),
    StatusItems,
    Settings,
    UiEffect(PluginUiEffect),
    Logs,
}

#[derive(Debug, Error)]
pub enum PluginHostError {
    #[error(transparent)]
    Settings(#[from] PluginSettingsError),
    #[error("未发现插件 {0}")]
    NotFound(String),
    #[error("插件 {0} 当前未运行")]
    NotRunning(String),
    #[error("插件 {0} 的消息队列已满")]
    QueueFull(String),
    #[error("插件 {plugin_id} 启动失败（{message}）")]
    StartFailed { plugin_id: String, message: String },
    #[error("插件 {0} 的监督任务异常退出")]
    SupervisorFailed(String),
}

/// 管理本次扫描发现的插件。生命周期操作在 Tokio 运行时上调用。
pub struct PluginHost {
    runtime: Arc<TetherRuntime>,
    plugins: BTreeMap<String, Plugin>,
    issues: Vec<PluginDiscoveryIssue>,
    settings: PluginSettingsStore,
    app: Mutex<PluginAppState>,
    events: broadcast::Sender<PluginHostEvent>,
}

impl PluginHost {
    /// 依次扫描用户配置、工作目录和应用包。`TETHER_PLUGINS_DIR` 可指定唯一目录。
    pub fn discover(runtime: Arc<TetherRuntime>) -> io::Result<Self> {
        if let Some(root) = env::var_os("TETHER_PLUGINS_DIR").filter(|root| !root.is_empty()) {
            return Ok(Self::discover_in(runtime, [PathBuf::from(root)]));
        }
        let roots = manifest::default_roots(
            env::home_dir().as_deref(),
            &env::current_dir()?,
            env::current_exe().ok().as_deref(),
        );
        Ok(Self::discover_in(runtime, roots))
    }

    /// 同一 ID 保留最先发现的有效清单。同一目录按路径顺序扫描。
    pub fn discover_in(
        runtime: Arc<TetherRuntime>,
        roots: impl IntoIterator<Item = impl AsRef<Path>>,
    ) -> Self {
        Self::discover_in_with_settings(runtime, roots, PluginSettingsStore::default())
    }

    pub fn discover_in_with_settings(
        runtime: Arc<TetherRuntime>,
        roots: impl IntoIterator<Item = impl AsRef<Path>>,
        settings: PluginSettingsStore,
    ) -> Self {
        let (discovered, mut issues) = manifest::scan(roots);
        let (events, _) = broadcast::channel(256);
        let plugins = discovered
            .into_iter()
            .map(|(id, (manifest_path, manifest))| {
                let settings_values = match settings.load(&manifest) {
                    Ok(effective) => visible_settings(&manifest, &effective),
                    Err(error) => {
                        issues.push(PluginDiscoveryIssue::Unavailable {
                            path: manifest_path.clone(),
                            message: error.to_string(),
                        });
                        visible_settings(&manifest, &Settings::new())
                    }
                };
                let plugin = Plugin {
                    process: AsyncMutex::new(None),
                    view: Arc::new(PluginView {
                        events: events.clone(),
                        data: Mutex::new(PluginData {
                            snapshot: PluginSnapshot {
                                manifest,
                                manifest_path,
                                state: PluginState::Stopped,
                                views: BTreeMap::new(),
                                status_items: Vec::new(),
                                settings_values,
                                logs: VecDeque::new(),
                                pid: None,
                                restart_count: 0,
                            },
                            sender: None,
                            started: false,
                            owned_requests: BTreeSet::new(),
                            received_secrets: false,
                        }),
                    }),
                };
                (id, plugin)
            })
            .collect();
        Self {
            runtime,
            plugins,
            issues,
            settings,
            app: Mutex::default(),
            events,
        }
    }

    pub fn discovery_issues(&self) -> &[PluginDiscoveryIssue] {
        &self.issues
    }

    pub fn list_plugins(&self) -> Vec<PluginSnapshot> {
        self.plugins
            .values()
            .map(|plugin| plugin.view.snapshot())
            .collect()
    }

    pub fn snapshot(&self, plugin_id: &str) -> Option<PluginSnapshot> {
        Some(self.plugins.get(plugin_id)?.view.snapshot())
    }

    /// 收到变更后可读取快照，订阅落后时可用 `list_plugins` 重新同步。
    pub fn subscribe(&self) -> broadcast::Receiver<PluginHostEvent> {
        self.events.subscribe()
    }

    pub async fn start_plugin(&self, plugin_id: &str) -> Result<(), PluginHostError> {
        let plugin = self.plugin(plugin_id)?;
        let mut process = plugin.process.lock().await;
        if let Some(running) = process.as_mut() {
            if !running.task.is_finished()
                && !running.stop.is_cancelled()
                && plugin.view.data.lock().unwrap().snapshot.state == PluginState::Running
            {
                return Ok(());
            }
            let _ = (&mut running.task).await;
            *process = None;
        }
        *process = Some(plugin.launch(plugin_id, self)?);
        Ok(())
    }

    pub async fn stop_plugin(&self, plugin_id: &str) -> Result<(), PluginHostError> {
        let plugin = self.plugin(plugin_id)?;
        let mut process = plugin.process.lock().await;
        plugin.stop(plugin_id, &mut process).await
    }

    pub async fn reload_plugin(&self, plugin_id: &str) -> Result<(), PluginHostError> {
        let plugin = self.plugin(plugin_id)?;
        let mut process = plugin.process.lock().await;
        plugin.stop(plugin_id, &mut process).await?;
        *process = Some(plugin.launch(plugin_id, self)?);
        Ok(())
    }

    /// 重载当前目录中的已发现插件，返回各个失败项。
    pub async fn reload_all(&self) -> BTreeMap<String, PluginHostError> {
        let mut errors = BTreeMap::new();
        for id in self.plugins.keys() {
            if let Err(error) = self.reload_plugin(id).await {
                errors.insert(id.clone(), error);
            }
        }
        errors
    }

    pub async fn stop_all(&self) -> BTreeMap<String, PluginHostError> {
        let mut errors = BTreeMap::new();
        for id in self.plugins.keys() {
            if let Err(error) = self.stop_plugin(id).await {
                errors.insert(id.clone(), error);
            }
        }
        errors
    }

    pub fn push_app_state(&self, app: PluginAppState) {
        let mut previous = self.app.lock().unwrap();
        if *previous != app {
            for plugin in self.plugins.values() {
                let data = plugin.view.data.lock().unwrap();
                let app = visible_app(&data.snapshot.manifest, &app);
                if app != visible_app(&data.snapshot.manifest, &previous) {
                    PluginView::send(&data, HostToPlugin::AppChanged { app });
                }
            }
            *previous = app;
        }
    }

    pub fn push_session_updated(&self, session: PluginSessionSummary) {
        self.broadcast(
            PluginPermission::ReadSessions,
            HostToPlugin::SessionUpdated { session },
        );
    }

    pub fn push_account_updated(&self, account: RunnerAccountInfo) {
        self.broadcast(
            PluginPermission::ReadAccounts,
            HostToPlugin::AccountUpdated { account },
        );
    }

    pub fn push_runners_updated(&self, runners: Vec<RunnerInfo>) {
        self.broadcast(
            PluginPermission::ReadRunners,
            HostToPlugin::RunnersUpdated { runners },
        );
    }

    fn broadcast(&self, permission: PluginPermission, message: HostToPlugin) {
        for plugin in self.plugins.values() {
            let data = plugin.view.data.lock().unwrap();
            if data.snapshot.manifest.permits(permission) {
                PluginView::send(&data, message.clone());
            }
        }
    }

    pub fn push_runtime_event(&self, event: RuntimeEvent) {
        match event {
            RuntimeEvent::SessionUpserted(session) => {
                let usage = self.runtime.session_usage(&session.id);
                self.push_session_updated(PluginSessionSummary::new(session, usage));
            }
            RuntimeEvent::UsageUpdated { session_id, usage } => {
                if let Ok(Some(session)) = self.runtime.get_session(&session_id) {
                    self.push_session_updated(PluginSessionSummary::new(session, Some(usage)));
                }
            }
            RuntimeEvent::AccountUpdated(account) => self.push_account_updated(account),
            RuntimeEvent::RunnerListUpdated(runners) => self.push_runners_updated(runners),
            RuntimeEvent::SessionEventAppended(event) => self.broadcast_session_event(event),
            _ => {}
        }
    }

    /// 排队后由各插件的监督任务异步写入。
    pub fn broadcast_session_event(&self, event: SessionEvent) {
        let terminal = matches!(
            event.kind,
            SessionEventKind::Completed { .. }
                | SessionEventKind::Failed { .. }
                | SessionEventKind::Cancelled
        );
        for plugin in self.plugins.values() {
            let mut data = plugin.view.data.lock().unwrap();
            let owned = event.request_id.as_ref().is_some_and(|id| {
                if terminal {
                    data.owned_requests.remove(id)
                } else {
                    data.owned_requests.contains(id)
                }
            });
            if owned
                || data
                    .snapshot
                    .manifest
                    .permits(PluginPermission::ReadSessionContent)
            {
                PluginView::send(
                    &data,
                    HostToPlugin::SessionEvent {
                        event: event.clone(),
                    },
                );
            }
        }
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
        let sender = data.sender.clone();
        let permit = match sender.as_ref().map(mpsc::Sender::try_reserve) {
            Some(Ok(permit)) => Some(permit),
            Some(Err(mpsc::error::TrySendError::Full(()))) => {
                return Err(PluginHostError::QueueFull(plugin_id.into()));
            }
            _ => None,
        };
        let manifest = &data.snapshot.manifest;
        let settings = self
            .settings
            .update(manifest, &self.runtime, values, clear)?;
        let visible = visible_settings(manifest, &settings);
        let received_secrets = permit.is_some() && has_secrets(manifest, &settings);
        if let Some(permit) = permit {
            permit.send(HostToPlugin::SettingsUpdated { settings });
        }
        data.received_secrets |= received_secrets;
        data.snapshot.settings_values = visible;
        let _ = self.events.send(PluginHostEvent {
            plugin_id: plugin_id.into(),
            change: PluginChange::Settings,
        });
        Ok(())
    }

    /// 返回排队结果，投递时的管道故障通过状态事件报告。
    pub fn dispatch_action(
        &self,
        plugin_id: &str,
        action_id: impl Into<String>,
        payload: Value,
    ) -> Result<(), PluginHostError> {
        self.dispatch_action_from(plugin_id, action_id, payload, "action", None)
    }

    pub fn dispatch_action_from(
        &self,
        plugin_id: &str,
        action_id: impl Into<String>,
        payload: Value,
        source: impl Into<String>,
        slot: Option<PluginSlot>,
    ) -> Result<(), PluginHostError> {
        let data = self.plugin(plugin_id)?.view.data.lock().unwrap();
        let sender = data
            .sender
            .as_ref()
            .ok_or_else(|| PluginHostError::NotRunning(plugin_id.into()))?;
        sender
            .try_send(HostToPlugin::Action {
                action_id: action_id.into(),
                payload,
                source: source.into(),
                slot,
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => PluginHostError::QueueFull(plugin_id.into()),
                mpsc::error::TrySendError::Closed(_) => {
                    PluginHostError::NotRunning(plugin_id.into())
                }
            })
    }

    fn plugin(&self, plugin_id: &str) -> Result<&Plugin, PluginHostError> {
        self.plugins
            .get(plugin_id)
            .ok_or_else(|| PluginHostError::NotFound(plugin_id.into()))
    }
}

struct Plugin {
    process: AsyncMutex<Option<RunningPlugin>>,
    view: Arc<PluginView>,
}

impl Plugin {
    fn launch(&self, plugin_id: &str, host: &PluginHost) -> Result<RunningPlugin, PluginHostError> {
        let app = host.app.lock().unwrap();
        let mut data = self.view.data.lock().unwrap();
        let path = &data.snapshot.manifest_path;
        let launch = || -> Result<_, String> {
            let (manifest, argv) =
                manifest::read_manifest(path).map_err(|error| error.to_string())?;
            if manifest.id != plugin_id {
                return Err("清单 id 已变更，请重新发现插件".into());
            }
            let settings = host
                .settings
                .load(&manifest)
                .map_err(|error| error.to_string())?;
            let data_dir = host.settings.data_dir.join(plugin_id);
            let cache_dir = host.settings.cache_dir.join(plugin_id);
            for dir in [&data_dir, &cache_dir] {
                fs::create_dir_all(dir)
                    .map_err(|error| format!("无法创建插件数据目录（{error}）"))?;
            }
            let runtime = &host.runtime;
            let snapshot = PluginSnapshotData {
                sessions: manifest
                    .permits(PluginPermission::ReadSessions)
                    .then(|| {
                        let usages = runtime.all_session_usages();
                        runtime.list_sessions().map(|sessions| {
                            sessions
                                .into_iter()
                                .map(|session| {
                                    let usage = usages.get(&session.id).cloned();
                                    PluginSessionSummary::new(session, usage)
                                })
                                .collect()
                        })
                    })
                    .transpose()
                    .map_err(|error| error.to_string())?,
                accounts: manifest
                    .permits(PluginPermission::ReadAccounts)
                    .then(|| runtime.accounts()),
                runners: manifest
                    .permits(PluginPermission::ReadRunners)
                    .then(|| runtime.runners()),
                workspaces: manifest
                    .permits(PluginPermission::ReadWorkspaces)
                    .then(|| runtime.list_workspaces())
                    .transpose()
                    .map_err(|error| error.to_string())?,
            };
            let init = HostToPlugin::Init {
                protocol_version: PROTOCOL_VERSION,
                plugin_id: plugin_id.into(),
                host_version: env!("CARGO_PKG_VERSION").into(),
                data_dir: data_dir.to_string_lossy().into_owned(),
                cache_dir: cache_dir.to_string_lossy().into_owned(),
                app: visible_app(&manifest, &app),
                snapshot,
                settings: settings.clone(),
            };
            let child = PluginChild::spawn(path, &argv)
                .map_err(|error| format!("无法创建子进程（{error}）"))?;
            Ok((manifest, init, settings, child))
        };
        let (manifest, init, settings, child) = match launch() {
            Ok(launch) => launch,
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
        let (sender, receiver) = mpsc::channel(OUTGOING_CAPACITY);
        let stop = CancellationToken::new();
        if data.started {
            data.snapshot.restart_count += 1;
        }
        data.started = true;
        data.sender = Some(sender);
        data.received_secrets = has_secrets(&manifest, &settings);
        data.snapshot.settings_values = visible_settings(&manifest, &settings);
        data.snapshot.manifest = manifest.clone();
        data.snapshot.state = PluginState::Running;
        data.snapshot.pid = Some(child.pid());
        data.snapshot.views.clear();
        data.snapshot.status_items.clear();
        drop(data);
        let _ = self.view.events.send(PluginHostEvent {
            plugin_id: plugin_id.into(),
            change: PluginChange::State(PluginState::Running),
        });
        let task = tokio::spawn(child.supervise(
            manifest,
            self.view.clone(),
            host.runtime.clone(),
            (init, receiver),
            stop.clone(),
        ));
        Ok(RunningPlugin { stop, task })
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
        if self.view.data.lock().unwrap().snapshot.state != PluginState::Stopped {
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

struct PluginView {
    data: Mutex<PluginData>,
    events: broadcast::Sender<PluginHostEvent>,
}

struct PluginData {
    snapshot: PluginSnapshot,
    sender: Option<mpsc::Sender<HostToPlugin>>,
    started: bool,
    owned_requests: BTreeSet<String>,
    received_secrets: bool,
}

fn visible_app(manifest: &PluginManifest, app: &PluginAppState) -> PluginAppState {
    PluginAppState {
        theme: app.theme,
        active_session_id: app
            .active_session_id
            .clone()
            .filter(|_| manifest.permits(PluginPermission::ReadSessions)),
    }
}

fn has_secrets(manifest: &PluginManifest, settings: &Settings) -> bool {
    manifest
        .settings
        .iter()
        .any(|field| field.secret && settings.contains_key(&field.key))
}

impl PluginView {
    fn send(data: &PluginData, message: HostToPlugin) {
        if let Some(sender) = &data.sender {
            let _ = sender.try_send(message);
        }
    }

    fn snapshot(&self) -> PluginSnapshot {
        self.data.lock().unwrap().snapshot.clone()
    }

    fn update(&self, change: PluginChange, update: impl FnOnce(&mut PluginData)) {
        let mut data = self.data.lock().unwrap();
        update(&mut data);
        let _ = self.events.send(PluginHostEvent {
            plugin_id: data.snapshot.manifest.id.clone(),
            change,
        });
    }

    fn log(&self, level: impl Into<String>, message: impl Into<String>) {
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
            data.sender = None;
            data.snapshot.state = state;
            data.snapshot.pid = None;
            data.snapshot.views.clear();
            data.snapshot.status_items.clear();
        });
    }
}
