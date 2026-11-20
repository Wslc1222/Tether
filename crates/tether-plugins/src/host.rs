mod process;

use crate::{manifest, HostToPlugin, PluginDiscoveryIssue, PluginManifest, PluginSlot, UiNode};
use process::PluginChild;
use std::{
    collections::{BTreeMap, VecDeque},
    env, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tether_core::{SessionEvent, TetherRuntime};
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
    Logs,
}

#[derive(Debug, Error)]
pub enum PluginHostError {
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
    events: broadcast::Sender<PluginHostEvent>,
}

impl PluginHost {
    /// 用户配置优先于工作目录。`TETHER_PLUGINS_DIR` 可覆盖这两个扫描目录。
    pub fn discover(runtime: Arc<TetherRuntime>) -> io::Result<Self> {
        if let Some(root) = env::var_os("TETHER_PLUGINS_DIR").filter(|root| !root.is_empty()) {
            return Ok(Self::discover_in(runtime, [PathBuf::from(root)]));
        }
        let roots = env::home_dir()
            .map(|home| home.join(".config/tether/plugins"))
            .into_iter()
            .chain([env::current_dir()?.join("plugins")]);
        Ok(Self::discover_in(runtime, roots))
    }

    /// 同一 ID 保留最先发现的有效清单。同一目录按路径顺序扫描。
    pub fn discover_in(
        runtime: Arc<TetherRuntime>,
        roots: impl IntoIterator<Item = impl AsRef<Path>>,
    ) -> Self {
        let (discovered, issues) = manifest::scan(roots);
        let (events, _) = broadcast::channel(256);
        let plugins = discovered
            .into_iter()
            .map(|(id, (manifest_path, manifest))| {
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
                                logs: VecDeque::new(),
                                pid: None,
                                restart_count: 0,
                            },
                            sender: None,
                            started: false,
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
        *process = Some(plugin.launch(plugin_id, self.runtime.clone())?);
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
        *process = Some(plugin.launch(plugin_id, self.runtime.clone())?);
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

    /// 排队后由各插件的监督任务异步写入。队列满时丢弃该插件的本次事件并记录日志。
    pub fn broadcast_session_event(&self, event: SessionEvent) {
        for plugin in self.plugins.values() {
            let data = plugin.view.data.lock().unwrap();
            let Some(sender) = data
                .sender
                .as_ref()
                .filter(|_| data.snapshot.manifest.permits("read_sessions"))
            else {
                continue;
            };
            let sent = sender.try_send(HostToPlugin::SessionEvent {
                event: event.clone(),
            });
            drop(data);
            if matches!(sent, Err(mpsc::error::TrySendError::Full(_))) {
                plugin
                    .view
                    .log("warning", "插件消息队列已满，已丢弃本次会话事件");
            }
        }
    }

    /// 返回排队结果，投递时的管道故障通过状态事件报告。
    pub fn dispatch_action(
        &self,
        plugin_id: &str,
        action_id: impl Into<String>,
        payload: serde_json::Value,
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
    fn launch(
        &self,
        plugin_id: &str,
        runtime: Arc<TetherRuntime>,
    ) -> Result<RunningPlugin, PluginHostError> {
        let path = self
            .view
            .data
            .lock()
            .unwrap()
            .snapshot
            .manifest_path
            .clone();
        let launch = || -> Result<_, String> {
            let (manifest, argv) =
                manifest::read_manifest(&path).map_err(|error| error.to_string())?;
            if manifest.id != plugin_id {
                return Err("清单 id 已变更，请重新发现插件".into());
            }
            let child = PluginChild::spawn(&path, &argv)
                .map_err(|error| format!("无法创建子进程（{error}）"))?;
            Ok((manifest, child))
        };
        let (manifest, child) = match launch() {
            Ok(launch) => launch,
            Err(message) => {
                let message = format!("{}：{message}", path.display());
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
        self.view
            .update(PluginChange::State(PluginState::Running), |data| {
                if data.started {
                    data.snapshot.restart_count += 1;
                }
                data.started = true;
                data.sender = Some(sender);
                data.snapshot.manifest = manifest.clone();
                data.snapshot.state = PluginState::Running;
                data.snapshot.pid = Some(child.pid());
                data.snapshot.views.clear();
            });
        let task = tokio::spawn(child.supervise(
            manifest,
            self.view.clone(),
            runtime,
            receiver,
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
}

impl PluginView {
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
        });
    }
}
