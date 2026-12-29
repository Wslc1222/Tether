use crate::{
    attachments::{AttachmentStore, PendingFiles, UnpublishedFiles},
    runners::{shell_quote, AgyRunner, CodexRunner},
    session::is_bot_prompt_sender,
    storage::now_ms,
    AccessMode, AccountState, AgentRunner, ApprovalDecision, AttachmentCleanup, AttachmentScan,
    EventBus, ImageAttachment, ManagedDraftFile, PendingApproval, PendingUserQuestion,
    PermissionMode, PromptImageSource, RunnerAccountInfo, RunnerBrand, RunnerControl, RunnerError,
    RunnerEvent, RunnerInfo, RunnerOutcome, RunnerRequest, RunnerSlashCommand, RunnerSteer,
    RuntimeEvent, Session, SessionEvent, SessionEventKind, SessionEventsPage, SessionOrigin,
    SessionStatus, SessionUsage, SqliteStore, StoreError, TokenBreakdown, TurnMetrics,
    UserQuestionResponse, Workspace, WorkspaceGroup,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use thiserror::Error;
use uuid::Uuid;

#[cfg(test)]
mod tests;
mod title;
pub use title::{
    GeneratedTitle, TitleGenerationConfig, TitleGenerationMessage, TitleGenerationRequest,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionUpdate {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_option_update",
        skip_serializing_if = "Option::is_none"
    )]
    pub model: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "deserialize_option_update",
        skip_serializing_if = "Option::is_none"
    )]
    pub thinking_level: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "deserialize_option_update",
        skip_serializing_if = "Option::is_none"
    )]
    pub service_tier: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "deserialize_option_update",
        skip_serializing_if = "Option::is_none"
    )]
    pub permission_mode: Option<Option<PermissionMode>>,
    #[serde(default)]
    pub unread: Option<bool>,
    #[serde(default)]
    pub unread_request_id: Option<String>,
}

fn deserialize_option_update<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}

fn normalize_selection(value: Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowUpMode {
    #[default]
    Steer,
    Queue,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedPrompt {
    pub id: String,
    pub session_id: String,
    pub sender: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageAttachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FollowUpOutcome {
    Started { request_id: String },
    Steered { request_id: String },
    Queued { queued_id: String },
}

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error(transparent)]
    Storage(#[from] StoreError),
    #[error("工作区路径不可用: {path:?}: {source}")]
    WorkspacePath {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("工作区路径不是目录: {0:?}")]
    NotDirectory(PathBuf),
    #[error("工作区路径指向了其他目录: {0:?}")]
    WorkspacePathChanged(PathBuf),
    #[error("已添加该工作区: {0:?}")]
    WorkspaceAlreadyAdded(PathBuf),
    #[error("工作区不存在: {0}")]
    WorkspaceNotFound(String),
    #[error("工作区分组不存在: {0}")]
    WorkspaceGroupNotFound(String),
    #[error("工作区分组名称不能为空")]
    EmptyWorkspaceGroupName,
    #[error("工作区排序无效，必须提供目标区域中的有效位置或完整顺序")]
    InvalidWorkspaceOrder,
    #[error("工作区有运行中的请求，请先取消: {0}")]
    WorkspaceBusy(String),
    #[error("Runner 未注册: {0}")]
    RunnerNotRegistered(String),
    #[error("没有可用的标题生成执行器")]
    NoAvailableRunner,
    #[error("生成标题失败: {0}")]
    TitleGeneration(#[from] RunnerError),
    #[error("会话不存在: {0}")]
    SessionNotFound(String),
    #[error("会话已有运行中的请求: {0}")]
    SessionBusy(String),
    #[error("会话没有运行中的请求: {0}")]
    SessionNotRunning(String),
    #[error("会话 {session_id} 没有待回答的问题: {question_id}")]
    QuestionNotPending {
        session_id: String,
        question_id: String,
    },
    #[error("会话 {session_id} 没有待确认的审批: {approval_id}")]
    ApprovalNotPending {
        session_id: String,
        approval_id: String,
    },
    #[error("审批选项不可用: {0}")]
    InvalidApprovalOption(String),
    #[error("提示词不能为空")]
    EmptyPrompt,
    #[error("Runner 不支持图片: {0}")]
    ImagesNotSupported(String),
    #[error("无法读取图片附件: {0:?}")]
    InvalidAttachment(PathBuf),
    #[error("无法启动后台执行线程: {0}")]
    Worker(#[source] std::io::Error),
    #[error("Runner 返回了无效的增量事件")]
    InvalidRunnerEvent,
}

/// Tether 会话引擎。界面和 Bot 适配器共享同一个运行时的克隆。
#[derive(Clone)]
pub struct TetherRuntime {
    inner: Arc<RuntimeInner>,
    pub bot_tools: Arc<crate::bot_tools::BotTools>,
}

struct RuntimeInner {
    attachments: Arc<AttachmentStore>,
    state: Mutex<RuntimeState>,
    runners: Mutex<BTreeMap<String, RegisteredRunner>>,
    bus: EventBus,
}

struct RegisteredRunner {
    runner: Arc<dyn AgentRunner>,
    info: Option<RunnerInfo>,
    account: AccountCache,
}

#[derive(Default)]
struct AccountCache {
    info: RunnerAccountInfo,
    last_probe: Option<Instant>,
    probing: bool,
}

type RunnerEnvProvider =
    Arc<dyn Fn(&str) -> Result<BTreeMap<String, String>, String> + Send + Sync>;

type RunnerSessionRevoker = Arc<dyn Fn(&str) + Send + Sync>;

struct RuntimeState {
    #[cfg(test)]
    fail_worker: bool,
    usages: HashMap<String, SessionUsage>,
    store: SqliteStore,
    title_generation: TitleGenerationConfig,
    permission_mode: PermissionMode,
    runner_env: BTreeMap<String, String>,
    runner_env_provider: Option<RunnerEnvProvider>,
    runner_session_revoker: Option<RunnerSessionRevoker>,
    active: HashMap<String, ActiveRequest>,
    queues: HashMap<String, VecDeque<(QueuedPrompt, PendingFiles)>>,
}

struct ActiveRequest {
    request_id: String,
    workspace_id: String,
    control: Arc<RunnerControl>,
    pending_question: Option<PendingUserQuestion>,
    approvals: VecDeque<PendingApproval>,
    supports_steer: bool,
    thinking_level: Option<String>,
    service_tier: Option<String>,
    has_thinking_override: bool,
    has_service_tier_override: bool,
    interrupt_for_steer: bool,
    requeued_steers: usize,
    steers: VecDeque<(RunnerSteer, PendingFiles)>,
    usage_updated: bool,
    timing: TurnTiming,
}

struct TurnTiming {
    // 各采样点用单调时钟相对 Prompt 的毫秒数表示。
    started_at: Instant,
    last_activity: Option<Instant>,
    dispatched_at_ms: Option<u64>,
    first_output_at_ms: Option<u64>,
    first_text_at_ms: Option<u64>,
    active_tools: HashMap<String, u32>,
    active_ids: HashSet<String>,
    seen_ids: HashSet<String>,
    budget: crate::budget::TurnBudget,
    tool_calls: u32,
    pause_started_at_ms: Option<u64>,
    tool_and_wait_ms: u64,
    post_first_output_pause_ms: u64,
    output_tokens: TurnTokenCount,
    reasoning_tokens: TurnTokenCount,
}

#[derive(Default)]
struct TurnTokenCount {
    baseline_total: Option<u64>,
    turn_last_total: Option<u64>,
    accumulated: Option<u64>,
    last_reported: Option<u64>,
}

impl TetherRuntime {
    /// 从数据库恢复会话，启动时将遗留的运行会话标记为已取消。
    pub fn new(store: SqliteStore) -> Result<Self, RuntimeError> {
        store.recover_interrupted_sessions()?;
        let usages = store.session_usages()?;
        Ok(Self {
            bot_tools: Arc::default(),
            inner: Arc::new(RuntimeInner {
                attachments: AttachmentStore::open(&store).map_err(StoreError::Io)?,
                state: Mutex::new(RuntimeState {
                    #[cfg(test)]
                    fail_worker: false,
                    title_generation: store.title_generation_config()?,
                    store,
                    usages,
                    permission_mode: PermissionMode::default(),
                    runner_env: BTreeMap::new(),
                    runner_env_provider: None,
                    runner_session_revoker: None,
                    active: HashMap::new(),
                    queues: HashMap::new(),
                }),
                runners: Mutex::default(),
                bus: EventBus::default(),
            }),
        })
    }

    pub fn open_default() -> Result<Self, RuntimeError> {
        Self::new(SqliteStore::open_default()?)
    }

    pub fn with_default_runners(store: SqliteStore) -> Result<Self, RuntimeError> {
        let runtime = Self::new(store)?;
        runtime.register_default_runners();
        Ok(runtime)
    }

    pub fn subscribe(&self) -> mpsc::Receiver<RuntimeEvent> {
        self.inner.bus.subscribe()
    }

    pub fn register_runner(&self, runner: Arc<dyn AgentRunner>) {
        self.install_runner(runner, None);
    }

    /// 注入传给后续执行器轮次的运行期环境变量（例如本地 Runner MCP 配置文件路径）。
    pub fn set_runner_env(&self, key: impl Into<String>, value: impl Into<String>) {
        let mut state = self.inner.state.lock().unwrap();
        state.runner_env.insert(key.into(), value.into());
    }

    /// 仅宿主使用。按会话生成运行期环境，回调在 Runner 工作线程中于状态锁外执行。
    pub fn set_runner_env_provider(&self, provider: Option<RunnerEnvProvider>) {
        self.inner.state.lock().unwrap().runner_env_provider = provider;
    }

    /// 仅宿主使用。会话删除成功后在状态锁外同步撤销凭据，删除方法返回前完成。
    pub fn set_runner_session_revoker(&self, revoker: Option<RunnerSessionRevoker>) {
        self.inner.state.lock().unwrap().runner_session_revoker = revoker;
    }

    /// 移除已注入的执行器运行期环境变量。
    pub fn remove_runner_env(&self, key: &str) {
        let mut state = self.inner.state.lock().unwrap();
        state.runner_env.remove(key);
    }

    /// 描述符已探测的执行器可立即在宿主中使用。
    pub fn register_available_runner(&self, runner: Arc<dyn AgentRunner>, info: RunnerInfo) {
        let id = info.id.clone();
        let available = info.available;
        self.install_runner(runner, Some(info));
        if available {
            let runtime = self.clone();
            thread::spawn(move || runtime.refresh_account(&id));
        }
    }

    fn install_runner(&self, runner: Arc<dyn AgentRunner>, info: Option<RunnerInfo>) {
        let id = runner.id().to_owned();
        let mut runners = self.inner.runners.lock().unwrap();
        let publish_added = info.is_some();
        let previous = runners.insert(
            id.clone(),
            RegisteredRunner {
                runner,
                info,
                account: AccountCache {
                    info: RunnerAccountInfo {
                        runner_id: id,
                        ..RunnerAccountInfo::default()
                    },
                    ..AccountCache::default()
                },
            },
        );
        if publish_added || previous.is_some_and(|entry| entry.info.is_some()) {
            self.inner
                .bus
                .publish(RuntimeEvent::RunnerListUpdated(Self::runner_infos(
                    &runners,
                )));
        }
    }

    /// 旧进程清理时只移除自己登记的实例。已开始的请求持有其独立 Arc。
    pub fn unregister_runner(&self, runner: &Arc<dyn AgentRunner>) -> bool {
        let mut runners = self.inner.runners.lock().unwrap();
        if !runners
            .get(runner.id())
            .is_some_and(|entry| Arc::ptr_eq(&entry.runner, runner))
        {
            return false;
        }
        runners.remove(runner.id());
        self.inner
            .bus
            .publish(RuntimeEvent::RunnerListUpdated(Self::runner_infos(
                &runners,
            )));
        true
    }

    fn runner_infos(runners: &BTreeMap<String, RegisteredRunner>) -> Vec<RunnerInfo> {
        runners
            .values()
            .filter_map(|entry| entry.info.clone())
            .collect()
    }

    pub fn register_default_runners(&self) {
        self.register_runner(Arc::new(CodexRunner));
        self.register_runner(Arc::new(AgyRunner::default()));
    }

    /// 读取已注册执行器的品牌描述，无需调用 CLI。
    pub fn runner_brands(&self) -> BTreeMap<String, RunnerBrand> {
        self.inner
            .runners
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(id, entry)| entry.runner.brand().map(|brand| (id.clone(), brand)))
            .collect()
    }

    /// 探测当前注册的 Runner 并广播结果。
    pub fn detect_runners(&self) -> Vec<RunnerInfo> {
        let runners: Vec<_> = self
            .inner
            .runners
            .lock()
            .unwrap()
            .values()
            .map(|entry| entry.runner.clone())
            .collect();
        let detected = runners
            .into_iter()
            .map(|runner| {
                let info = runner.detect();
                (runner, info)
            })
            .collect::<Vec<_>>();
        let info = {
            let mut registry = self.inner.runners.lock().unwrap();
            for (runner, info) in detected {
                if let Some(entry) = registry
                    .get_mut(runner.id())
                    .filter(|entry| Arc::ptr_eq(&entry.runner, &runner))
                {
                    entry.info = Some(info);
                }
            }
            let info = Self::runner_infos(&registry);
            self.inner
                .bus
                .publish(RuntimeEvent::RunnerListUpdated(info.clone()));
            info
        };
        for runner in info.iter().filter(|runner| runner.available) {
            let runtime = self.clone();
            let id = runner.id.clone();
            thread::spawn(move || runtime.refresh_account(&id));
        }
        info
    }

    pub fn runners(&self) -> Vec<RunnerInfo> {
        Self::runner_infos(&self.inner.runners.lock().unwrap())
    }

    pub fn list_runner_commands(
        &self,
        runner_id: &str,
        workspace_id: &str,
        session_id: Option<&str>,
    ) -> Result<Vec<RunnerSlashCommand>, RuntimeError> {
        let runner = self.runner(runner_id)?;
        let (workspace, external_id) = {
            let state = self.inner.state.lock().unwrap();
            let workspace = state.workspace(workspace_id)?;
            let external_id = if let Some(id) = session_id {
                let session = state.session(id)?;
                if session.workspace_id != workspace_id || session.runner_id != runner_id {
                    return Err(RuntimeError::SessionNotFound(id.into()));
                }
                session.external_session_id
            } else {
                None
            };
            (workspace, external_id)
        };
        if canonical_directory(&workspace.path)? != workspace.path {
            return Err(RuntimeError::WorkspacePathChanged(workspace.path));
        }
        Ok(runner.list_commands(&workspace.path, external_id.as_deref()))
    }

    pub fn session_usage(&self, session_id: &str) -> Option<SessionUsage> {
        self.inner
            .state
            .lock()
            .unwrap()
            .usages
            .get(session_id)
            .cloned()
    }

    pub fn all_session_usages(&self) -> HashMap<String, SessionUsage> {
        self.inner.state.lock().unwrap().usages.clone()
    }

    pub fn accounts(&self) -> Vec<RunnerAccountInfo> {
        self.inner
            .runners
            .lock()
            .unwrap()
            .values()
            .map(|entry| entry.account.info.clone())
            .collect()
    }

    pub fn refresh_account(&self, runner_id: &str) -> RunnerAccountInfo {
        let (runner, initial) = {
            let mut registry = self.inner.runners.lock().unwrap();
            let Some(registered) = registry.get_mut(runner_id) else {
                return RunnerAccountInfo {
                    runner_id: runner_id.into(),
                    state: AccountState::Error,
                    message: Some("执行器未注册".into()),
                    ..RunnerAccountInfo::default()
                };
            };
            let entry = &mut registered.account;
            if entry.probing
                || entry
                    .last_probe
                    .is_some_and(|time| time.elapsed() < Duration::from_secs(60))
            {
                return entry.info.clone();
            }
            entry.probing = true;
            (registered.runner.clone(), entry.info.updated_at_ms)
        };
        let probed = panic::catch_unwind(AssertUnwindSafe(|| runner.probe_account()));
        let state = match &probed {
            Ok(_) => AccountState::Unsupported,
            Err(_) => AccountState::Error,
        };
        let info = probed.ok().flatten().unwrap_or_else(|| RunnerAccountInfo {
            runner_id: runner_id.into(),
            state,
            updated_at_ms: Some(now_ms()),
            ..RunnerAccountInfo::default()
        });

        let mut registry = self.inner.runners.lock().unwrap();
        let Some(registered) = registry.get_mut(runner_id) else {
            return info;
        };
        if !Arc::ptr_eq(&registered.runner, &runner) {
            return registered.account.info.clone();
        }
        let entry = &mut registered.account;
        entry.last_probe = Some(Instant::now());
        entry.probing = false;
        if entry.info.updated_at_ms == initial || entry.info.state != AccountState::Ok {
            entry.info = info;
            self.inner
                .bus
                .publish(RuntimeEvent::AccountUpdated(entry.info.clone()));
        }
        entry.info.clone()
    }

    pub fn title_generation_config(&self) -> TitleGenerationConfig {
        self.inner.state.lock().unwrap().title_generation.clone()
    }

    pub fn set_title_generation_config(
        &self,
        mut config: TitleGenerationConfig,
    ) -> Result<TitleGenerationConfig, RuntimeError> {
        config.runner_id = normalize_selection(config.runner_id);
        config.model = normalize_selection(config.model);
        config.thinking_level = normalize_selection(config.thinking_level);
        config.service_tier = normalize_selection(config.service_tier);
        let mut state = self.inner.state.lock().unwrap();
        state.store.set_title_generation_config(&config)?;
        state.title_generation = config.clone();
        self.inner
            .bus
            .publish(RuntimeEvent::TitleGenerationConfigUpdated {
                config: config.clone(),
            });
        Ok(config)
    }

    /// 显式调用不受自动生成开关限制。生成期间不占用会话轮次。
    pub fn generate_session_title(
        &self,
        request: TitleGenerationRequest,
    ) -> Result<GeneratedTitle, RuntimeError> {
        self.generate_title(request, None)
    }

    pub fn permission_mode(&self) -> PermissionMode {
        self.inner.state.lock().unwrap().permission_mode
    }

    pub fn set_permission_mode(&self, mode: PermissionMode) {
        let mut state = self.inner.state.lock().unwrap();
        if state.permission_mode == mode {
            return;
        }
        state.permission_mode = mode;
        drop(state);
        self.inner
            .bus
            .publish(RuntimeEvent::PermissionModeUpdated { mode });
    }

    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, RuntimeError> {
        Ok(self.inner.state.lock().unwrap().store.list_workspaces()?)
    }

    pub fn add_workspace(
        &self,
        path: impl AsRef<Path>,
        access_mode: AccessMode,
    ) -> Result<Workspace, RuntimeError> {
        let path = canonical_directory(path.as_ref())?;
        let state = self.inner.state.lock().unwrap();
        if state.store.contains_workspace_path(&path)? {
            return Err(RuntimeError::WorkspaceAlreadyAdded(path));
        }
        let workspace = Workspace {
            id: Uuid::new_v4().to_string(),
            name: path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            path,
            access_mode,
            default_runner: None,
            group_id: None,
            sort_order: state.store.next_workspace_order()?,
        };
        state.store.create_workspace(&workspace)?;
        self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
        Ok(workspace)
    }

    pub fn list_workspace_groups(&self) -> Result<Vec<WorkspaceGroup>, RuntimeError> {
        Ok(self
            .inner
            .state
            .lock()
            .unwrap()
            .store
            .list_workspace_groups()?)
    }

    pub fn create_workspace_group(&self, name: &str) -> Result<WorkspaceGroup, RuntimeError> {
        let name = workspace_group_name(name)?;
        let state = self.inner.state.lock().unwrap();
        let group = state
            .store
            .create_workspace_group(Uuid::new_v4().to_string(), name.into())?;
        self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
        Ok(group)
    }

    pub fn rename_workspace_group(&self, group_id: &str, name: &str) -> Result<(), RuntimeError> {
        let name = workspace_group_name(name)?;
        let state = self.inner.state.lock().unwrap();
        if !state.store.rename_workspace_group(group_id, name)? {
            return Err(RuntimeError::WorkspaceGroupNotFound(group_id.into()));
        }
        self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
        Ok(())
    }

    pub fn delete_workspace_group(&self, group_id: &str) -> Result<(), RuntimeError> {
        let state = self.inner.state.lock().unwrap();
        if !state.store.delete_workspace_group(group_id)? {
            return Err(RuntimeError::WorkspaceGroupNotFound(group_id.into()));
        }
        self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
        Ok(())
    }

    pub fn move_workspace(
        &self,
        workspace_id: &str,
        group_id: Option<&str>,
        before_workspace_id: Option<&str>,
    ) -> Result<(), RuntimeError> {
        let state = self.inner.state.lock().unwrap();
        let workspace = state.workspace(workspace_id)?;
        state.ensure_workspace_group(group_id)?;
        if before_workspace_id == Some(workspace_id) && workspace.group_id.as_deref() == group_id {
            return Ok(());
        }
        let current = state.store.workspace_ids(group_id)?;
        let mut order = current.clone();
        order.retain(|id| id != workspace_id);
        let position = match before_workspace_id {
            Some(before) => order
                .iter()
                .position(|id| id == before)
                .ok_or(RuntimeError::InvalidWorkspaceOrder)?,
            None => order.len(),
        };
        order.insert(position, workspace.id);
        if current != order {
            state.store.reorder_workspaces(group_id, &order)?;
            self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
        }
        Ok(())
    }

    pub fn reorder_workspaces(
        &self,
        group_id: Option<&str>,
        workspace_ids: &[String],
    ) -> Result<(), RuntimeError> {
        let state = self.inner.state.lock().unwrap();
        state.ensure_workspace_group(group_id)?;
        let current = state.store.workspace_ids(group_id)?;
        if current != workspace_ids {
            ensure_workspace_order(workspace_ids, &current)?;
            state.store.reorder_workspaces(group_id, workspace_ids)?;
            self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
        }
        Ok(())
    }

    pub fn reorder_workspace_groups(&self, group_ids: &[String]) -> Result<(), RuntimeError> {
        let state = self.inner.state.lock().unwrap();
        let current: Vec<_> = state
            .store
            .list_workspace_groups()?
            .into_iter()
            .map(|group| group.id)
            .collect();
        if current != group_ids {
            ensure_workspace_order(group_ids, &current)?;
            state.store.reorder_workspace_groups(group_ids)?;
            self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
        }
        Ok(())
    }

    pub fn set_workspace_access_mode(
        &self,
        id: &str,
        access_mode: AccessMode,
    ) -> Result<(), RuntimeError> {
        let state = self.inner.state.lock().unwrap();
        let mut workspace = state.workspace(id)?;
        if workspace.access_mode != access_mode {
            state.ensure_workspace_idle(id)?;
            workspace.access_mode = access_mode;
            state.store.update_workspace(&workspace)?;
            self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
        }
        Ok(())
    }

    pub fn update_workspace_default_runner(
        &self,
        id: &str,
        runner_id: Option<&str>,
    ) -> Result<(), RuntimeError> {
        if let Some(runner_id) = runner_id {
            self.runner(runner_id)?;
        }
        let state = self.inner.state.lock().unwrap();
        let mut workspace = state.workspace(id)?;
        if workspace.default_runner.as_deref() != runner_id {
            workspace.default_runner = runner_id.map(str::to_owned);
            state.store.update_workspace(&workspace)?;
            self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
        }
        Ok(())
    }

    /// 删除工作区和它在 Tether 中的会话及时间线。运行中的请求需先结束。
    pub fn remove_workspace(&self, id: &str) -> Result<(), RuntimeError> {
        let mut state = self.inner.state.lock().unwrap();
        state.ensure_workspace_idle(id)?;
        let sessions = state.store.list_sessions(Some(id))?;
        let mut files = Vec::new();
        for session in &sessions {
            if session.status == SessionStatus::Running {
                return Err(RuntimeError::WorkspaceBusy(id.into()));
            }
            files.extend(
                self.inner
                    .attachments
                    .registered(&state.store, &session.id)?,
            );
        }
        if !state.store.remove_workspace(id)? {
            return Err(RuntimeError::WorkspaceNotFound(id.into()));
        }
        self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
        for session in &sessions {
            if let Some(queue) = state.queues.remove(&session.id) {
                for (_, pending) in queue {
                    files.extend(pending.paths);
                }
            }
            state.usages.remove(&session.id);
            self.inner
                .bus
                .publish(RuntimeEvent::SessionDeleted(session.id.clone()));
        }
        let revoker = state.runner_session_revoker.clone();
        drop(state);
        if let Some(revoke) = revoker {
            for session in sessions {
                revoke(&session.id);
            }
        }
        self.reclaim_attachments(files);
        Ok(())
    }

    pub fn create_session(
        &self,
        workspace_id: &str,
        runner_id: &str,
        origin: SessionOrigin,
        title: impl Into<String>,
        model: Option<String>,
        thinking_level: Option<String>,
    ) -> Result<Session, RuntimeError> {
        self.create_session_with_external_id(
            workspace_id,
            runner_id,
            origin,
            title,
            None,
            model,
            thinking_level,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_session_with_external_id(
        &self,
        workspace_id: &str,
        runner_id: &str,
        origin: SessionOrigin,
        title: impl Into<String>,
        external_session_id: Option<String>,
        model: Option<String>,
        thinking_level: Option<String>,
    ) -> Result<Session, RuntimeError> {
        self.create_session_with_options(
            workspace_id,
            runner_id,
            origin,
            title,
            external_session_id,
            model,
            thinking_level,
            None,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_session_with_options(
        &self,
        workspace_id: &str,
        runner_id: &str,
        origin: SessionOrigin,
        title: impl Into<String>,
        external_session_id: Option<String>,
        model: Option<String>,
        thinking_level: Option<String>,
        service_tier: Option<String>,
        permission_mode: Option<PermissionMode>,
        owner_plugin: Option<String>,
    ) -> Result<Session, RuntimeError> {
        self.runner(runner_id)?;
        let state = self.inner.state.lock().unwrap();
        state.workspace(workspace_id)?;
        let mut session = Session::new(
            workspace_id,
            runner_id,
            origin,
            title.into(),
            model,
            thinking_level,
        );
        session.external_session_id = external_session_id.filter(|id| !id.trim().is_empty());
        session.service_tier = normalize_selection(service_tier);
        session.permission_mode = permission_mode;
        session.owner_plugin = owner_plugin;
        state.store.create_session(&session)?;
        self.inner
            .bus
            .publish(RuntimeEvent::SessionUpserted(session.clone()));
        Ok(session)
    }

    pub fn list_sessions(&self) -> Result<Vec<Session>, RuntimeError> {
        Ok(self.inner.state.lock().unwrap().store.list_sessions(None)?)
    }

    pub fn list_sessions_scoped(
        &self,
        workspace_id: Option<&str>,
        scope: crate::SessionScope,
        owner_plugin: Option<&str>,
    ) -> Result<Vec<Session>, RuntimeError> {
        Ok(self
            .inner
            .state
            .lock()
            .unwrap()
            .store
            .list_sessions_scoped(workspace_id, scope, owner_plugin)?)
    }

    pub fn list_session_changes_scoped(
        &self,
        cursor: u64,
        limit: usize,
        workspace_id: Option<&str>,
        scope: crate::SessionScope,
        owner_plugin: Option<&str>,
    ) -> Result<crate::SessionChangesPage, RuntimeError> {
        Ok(self
            .inner
            .state
            .lock()
            .unwrap()
            .store
            .list_session_changes_scoped(cursor, limit, workspace_id, scope, owner_plugin)?)
    }

    pub fn list_session_changes(
        &self,
        cursor: u64,
        limit: usize,
        workspace_id: Option<&str>,
    ) -> Result<crate::SessionChangesPage, RuntimeError> {
        Ok(self
            .inner
            .state
            .lock()
            .unwrap()
            .store
            .list_session_changes(cursor, limit, workspace_id)?)
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>, RuntimeError> {
        Ok(self.inner.state.lock().unwrap().store.get_session(id)?)
    }

    /// 删除 Tether 中的会话及其时间线。运行中的请求需先结束。
    pub fn delete_session(&self, session_id: &str) -> Result<(), RuntimeError> {
        let mut state = self.inner.state.lock().unwrap();
        let session = state.session(session_id)?;
        if state.active.contains_key(session_id) || session.status == SessionStatus::Running {
            return Err(RuntimeError::SessionBusy(session_id.into()));
        }
        let mut files = self
            .inner
            .attachments
            .registered(&state.store, session_id)?;
        if !state.store.delete_session(session_id)? {
            return Err(RuntimeError::SessionNotFound(session_id.into()));
        }
        if let Some(queue) = state.queues.remove(session_id) {
            for (_, pending) in queue {
                files.extend(pending.paths);
            }
        }
        state.usages.remove(session_id);
        self.inner
            .bus
            .publish(RuntimeEvent::SessionDeleted(session_id.into()));
        let revoker = state.runner_session_revoker.clone();
        drop(state);
        if let Some(revoke) = revoker {
            revoke(session_id);
        }
        self.reclaim_attachments(files);
        Ok(())
    }

    pub fn update_session_options(
        &self,
        session_id: &str,
        model: Option<String>,
        thinking_level: Option<String>,
    ) -> Result<Session, RuntimeError> {
        self.update_session(
            session_id,
            SessionUpdate {
                model: Some(model),
                thinking_level: Some(thinking_level),
                ..SessionUpdate::default()
            },
        )
    }

    pub fn update_session(
        &self,
        session_id: &str,
        update: SessionUpdate,
    ) -> Result<Session, RuntimeError> {
        let state = self.inner.state.lock().unwrap();
        let mut session = state.session(session_id)?;
        let changing_options = update.model.is_some()
            || update.thinking_level.is_some()
            || update.service_tier.is_some()
            || update.permission_mode.is_some();
        if changing_options
            && (state.active.contains_key(session_id) || session.status == SessionStatus::Running)
        {
            return Err(RuntimeError::SessionBusy(session_id.into()));
        }
        let title = update
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty());
        if let Some(title) = title {
            title.clone_into(&mut session.title);
            session.title_customized = true;
        }
        if let Some(model) = update.model {
            session.model = model.filter(|value| !value.trim().is_empty());
        }
        if let Some(thinking_level) = update.thinking_level {
            session.thinking_level = thinking_level.filter(|value| !value.trim().is_empty());
        }
        if let Some(service_tier) = update.service_tier {
            session.service_tier = normalize_selection(service_tier);
        }
        if let Some(permission_mode) = update.permission_mode {
            session.permission_mode = permission_mode;
        }
        let unread_update = match (
            update.unread,
            update.unread_request_id.as_deref().map(str::trim),
        ) {
            (unread, None) => unread,
            (Some(unread), Some(expected)) if !expected.is_empty() => {
                let matches = match state.active.get(session_id) {
                    Some(active) => active.request_id == expected,
                    None => state.store.latest_request_id(session_id)?.as_deref() == Some(expected),
                };
                matches.then_some(unread)
            }
            _ => None,
        };
        if let Some(unread) = unread_update {
            session.unread = unread;
        }
        state
            .store
            .update_session_with_title_edit(&session, title.is_some())?;
        self.inner
            .bus
            .publish(RuntimeEvent::SessionUpserted(session.clone()));
        if let Some(unread) = unread_update {
            self.inner.bus.publish(RuntimeEvent::SessionUnreadUpdated {
                session_id: session.id.clone(),
                unread,
            });
        }
        Ok(session)
    }

    pub fn list_session_events(&self, session_id: &str) -> Result<Vec<SessionEvent>, RuntimeError> {
        Ok(self
            .inner
            .state
            .lock()
            .unwrap()
            .store
            .list_session_events(session_id)?)
    }

    pub fn list_session_events_page(
        &self,
        session_id: &str,
        before_id: Option<&str>,
        limit: usize,
    ) -> Result<SessionEventsPage, RuntimeError> {
        Ok(self
            .inner
            .state
            .lock()
            .unwrap()
            .store
            .list_session_events_page(session_id, before_id, limit)?)
    }

    /// 读取同一时刻的会话状态和时间线，用于按请求汇总进度。
    pub fn session_timeline(
        &self,
        session_id: &str,
    ) -> Result<(Session, Vec<SessionEvent>), RuntimeError> {
        let state = self.inner.state.lock().unwrap();
        Ok((
            state.session(session_id)?,
            state.store.list_session_events(session_id)?,
        ))
    }

    /// 创建仅由当前宿主持有的临时草稿，最后一个句柄释放时清理。
    pub fn stage_draft_image(
        &self,
        bytes: &[u8],
        mime_type: &str,
        name: Option<String>,
    ) -> std::io::Result<Arc<ManagedDraftFile>> {
        self.inner.attachments.stage(bytes, mime_type, name)
    }

    fn with_attachment_references<T>(
        &self,
        operation: impl FnOnce(&AttachmentStore, HashSet<std::ffi::OsString>) -> std::io::Result<T>,
    ) -> Result<T, StoreError> {
        let attachments = &self.inner.attachments;
        let _gate = attachments.gate.write().unwrap();
        let _lock = attachments.maintenance()?;
        let mut refs = HashSet::new();
        {
            let state = self.inner.state.lock().unwrap();
            for (prompt, _) in state.queues.values().flatten() {
                refs.extend(prompt.images.iter().map(|i| i.path.clone()));
            }
            for (steer, _) in state.active.values().flat_map(|a| &a.steers) {
                refs.extend(steer.images.iter().map(|i| i.path.clone()));
            }
        }
        if !attachments.disk_references(&mut refs)? {
            attachments.read_references(&self.inner.state.lock().unwrap().store.db, &mut refs)?;
        }
        Ok(operation(
            attachments,
            AttachmentStore::referenced_names(refs),
        )?)
    }

    fn reclaim_attachments(&self, mut files: Vec<String>) {
        if files.is_empty() {
            return;
        }
        // 删除事务已提交。无法核实归属或剩余引用时，保留文件供后续显式扫描。
        let _ = self.with_attachment_references(|attachments, names| {
            files.retain(|rel| {
                Path::new(rel)
                    .file_name()
                    .is_some_and(|name| !names.contains(name))
            });
            attachments.remove_files(files);
            Ok(())
        });
    }

    /// 只读扫描，返回本运行时最近一次扫描的确认令牌。
    pub fn scan_orphan_attachments(&self) -> Result<AttachmentScan, StoreError> {
        self.with_attachment_references(AttachmentStore::scan)
    }

    /// 再次核对引用，只处理上次扫描且未发生变化的图片。
    pub fn cleanup_orphan_attachments(&self, token: &str) -> Result<AttachmentCleanup, StoreError> {
        self.with_attachment_references(|attachments, refs| attachments.cleanup(token, refs))
    }

    /// 将提示词和运行状态一起提交，再放行后台 Runner。
    pub fn send_prompt(
        &self,
        session_id: &str,
        sender: impl Into<String>,
        prompt: impl Into<String>,
    ) -> Result<String, RuntimeError> {
        self.send_prompt_with_images(session_id, sender, prompt, Vec::new())
    }

    pub fn send_prompt_with_images(
        &self,
        session_id: &str,
        sender: impl Into<String>,
        prompt: impl Into<String>,
        images: Vec<ImageAttachment>,
    ) -> Result<String, RuntimeError> {
        self.send_prompt_with_options(session_id, sender, prompt, images, None, None)
    }

    /// 开始新轮次，可单独指定本轮思考档位和服务档位。
    pub fn send_prompt_with_options(
        &self,
        session_id: &str,
        sender: impl Into<String>,
        prompt: impl Into<String>,
        images: Vec<ImageAttachment>,
        thinking_level: Option<String>,
        service_tier: Option<String>,
    ) -> Result<String, RuntimeError> {
        match self.submit_image_sources(
            session_id,
            sender.into(),
            prompt.into(),
            images
                .into_iter()
                .map(PromptImageSource::Borrowed)
                .collect(),
            None,
            thinking_level,
            service_tier,
        )? {
            FollowUpOutcome::Started { request_id } => Ok(request_id),
            _ => unreachable!("普通发送只启动新轮次"),
        }
    }

    pub fn submit_follow_up(
        &self,
        session_id: &str,
        sender: impl Into<String>,
        prompt: impl Into<String>,
        images: Vec<ImageAttachment>,
        mode: FollowUpMode,
    ) -> Result<FollowUpOutcome, RuntimeError> {
        self.submit_follow_up_with_options(session_id, sender, prompt, images, mode, None, None)
    }

    /// 追加指令，指定思考档位或服务档位时由新轮次执行。
    #[allow(clippy::too_many_arguments)]
    pub fn submit_follow_up_with_options(
        &self,
        session_id: &str,
        sender: impl Into<String>,
        prompt: impl Into<String>,
        images: Vec<ImageAttachment>,
        mode: FollowUpMode,
        thinking_level: Option<String>,
        service_tier: Option<String>,
    ) -> Result<FollowUpOutcome, RuntimeError> {
        self.submit_image_sources(
            session_id,
            sender.into(),
            prompt.into(),
            images
                .into_iter()
                .map(PromptImageSource::Borrowed)
                .collect(),
            Some(mode),
            thinking_level,
            service_tier,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn submit_image_sources(
        &self,
        session_id: &str,
        sender: String,
        text: String,
        sources: Vec<PromptImageSource>,
        mode: Option<FollowUpMode>,
        thinking_level: Option<String>,
        service_tier: Option<String>,
    ) -> Result<FollowUpOutcome, RuntimeError> {
        if text.trim().is_empty() && sources.is_empty() {
            return Err(RuntimeError::EmptyPrompt);
        }
        let _ingest = (!sources.is_empty()).then(|| self.inner.attachments.gate.read().unwrap());
        let mut files = UnpublishedFiles::new(self.inner.attachments.clone());
        if sources
            .iter()
            .any(|s| !matches!(s, PromptImageSource::Borrowed(_)))
        {
            let state = self.inner.state.lock().unwrap();
            if mode.is_none() && state.active.contains_key(session_id) {
                return Err(RuntimeError::SessionBusy(session_id.into()));
            }
            let session = state.session(session_id)?;
            if !self.runner(&session.runner_id)?.supports_images() {
                return Err(RuntimeError::ImagesNotSupported(session.runner_id));
            }
        }
        let mut images = sources
            .into_iter()
            .map(|source| files.ingest(session_id, source))
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::Io)?;
        let mut state = self.inner.state.lock().unwrap();
        if mode.is_none() && state.active.contains_key(session_id) {
            return Err(RuntimeError::SessionBusy(session_id.into()));
        }
        let (session, runner, workspace) = self.prepare_prompt(&state, session_id, &mut images)?;
        let thinking_level = normalize_selection(thinking_level);
        let service_tier = normalize_selection(service_tier);
        let RuntimeState { active, queues, .. } = &mut *state;
        if let (Some(mode), Some(active)) = (mode, active.get_mut(session_id)) {
            let mode = if mode == FollowUpMode::Steer
                && (thinking_level.is_some()
                    || service_tier.is_some()
                    || runner.command_needs_new_turn(&workspace.path, &text))
            {
                FollowUpMode::Queue
            } else {
                mode
            };
            let cancelled = active.control.cancellation().is_cancelled();
            if mode == FollowUpMode::Steer && active.supports_steer && !cancelled {
                let steer = RunnerSteer {
                    sender,
                    prompt: text,
                    images,
                };
                active.steers.push_back((steer.clone(), files.publish()));
                active.control.push_steer(steer);
                return Ok(FollowUpOutcome::Steered {
                    request_id: active.request_id.clone(),
                });
            }
            let queued_id = Uuid::new_v4().to_string();
            let mut prompt = QueuedPrompt {
                id: queued_id.clone(),
                session_id: session_id.into(),
                sender,
                text,
                images,
                thinking_level,
                service_tier,
            };
            let queue = queues.entry(session_id.into()).or_default();
            let outcome = match mode {
                FollowUpMode::Steer if active.interrupt_for_steer || !cancelled => {
                    prompt.thinking_level = prompt
                        .thinking_level
                        .or_else(|| active.thinking_level.clone());
                    prompt.service_tier =
                        prompt.service_tier.or_else(|| active.service_tier.clone());
                    queue.push_front((prompt, files.publish()));
                    active.interrupt_for_steer = true;
                    active.control.cancellation().cancel();
                    FollowUpOutcome::Steered {
                        request_id: active.request_id.clone(),
                    }
                }
                FollowUpMode::Queue | FollowUpMode::Steer => {
                    queue.push_back((prompt, files.publish()));
                    FollowUpOutcome::Queued { queued_id }
                }
            };
            self.publish_queue(&mut state, session_id);
            return Ok(outcome);
        }
        let prompt = QueuedPrompt {
            id: Uuid::new_v4().to_string(),
            session_id: session_id.into(),
            sender,
            text,
            images,
            thinking_level,
            service_tier,
        };
        let request_id =
            self.start_request(&mut state, session, runner, workspace, prompt, &files.paths)?;
        files.paths.clear();
        Ok(FollowUpOutcome::Started { request_id })
    }

    pub fn list_queued_prompts(&self, session_id: &str) -> Vec<QueuedPrompt> {
        self.inner.state.lock().unwrap().queued_prompts(session_id)
    }

    pub fn pending_question(&self, session_id: &str) -> Option<PendingUserQuestion> {
        self.inner
            .state
            .lock()
            .unwrap()
            .active
            .get(session_id)?
            .pending_question
            .clone()
    }

    pub fn pending_questions(&self) -> HashMap<String, PendingUserQuestion> {
        self.inner
            .state
            .lock()
            .unwrap()
            .active
            .values()
            .filter_map(|active| {
                let question = active.pending_question.as_ref()?;
                Some((question.session_id.clone(), question.clone()))
            })
            .collect()
    }

    pub fn answer_question(
        &self,
        session_id: &str,
        question_id: &str,
        response: UserQuestionResponse,
    ) -> Result<(), RuntimeError> {
        let mut state = self.inner.state.lock().unwrap();
        let Some(active) = state.active.get_mut(session_id) else {
            state.session(session_id)?;
            return Err(RuntimeError::SessionNotRunning(session_id.into()));
        };
        let not_pending = || RuntimeError::QuestionNotPending {
            session_id: session_id.into(),
            question_id: question_id.into(),
        };
        if !active.has_pending_question(question_id) {
            return Err(not_pending());
        }
        active.pending_question = None;
        let resolved = active.control.resolve_question(question_id, response);
        active.update_pause(active.elapsed_ms());
        self.inner.bus.publish(RuntimeEvent::QuestionUpdated {
            session_id: session_id.into(),
            question: None,
        });
        if resolved {
            Ok(())
        } else {
            Err(not_pending())
        }
    }

    pub fn pending_approval(&self, session_id: &str) -> Option<PendingApproval> {
        self.inner
            .state
            .lock()
            .unwrap()
            .active
            .get(session_id)?
            .approvals
            .front()
            .cloned()
    }

    pub fn pending_approvals(&self) -> HashMap<String, PendingApproval> {
        self.inner
            .state
            .lock()
            .unwrap()
            .active
            .iter()
            .filter_map(|(id, active)| Some((id.clone(), active.approvals.front()?.clone())))
            .collect()
    }

    pub fn respond_approval(
        &self,
        session_id: &str,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<(), RuntimeError> {
        let mut state = self.inner.state.lock().unwrap();
        let not_pending = || RuntimeError::ApprovalNotPending {
            session_id: session_id.into(),
            approval_id: approval_id.into(),
        };
        let RuntimeState { active, store, .. } = &mut *state;
        let active = active.get_mut(session_id).ok_or_else(not_pending)?;
        let approval = active
            .approvals
            .front()
            .filter(|approval| {
                approval.approval_id == approval_id && !active.control.cancellation().is_cancelled()
            })
            .ok_or_else(not_pending)?;
        if let ApprovalDecision::Selected(id) = &decision {
            if !approval.options.iter().any(|option| option.id == *id) {
                return Err(RuntimeError::InvalidApprovalOption(id.clone()));
            }
        }
        let resolved = active.control.resolve_approval(approval_id, decision);
        self.remove_approval(store, active, session_id, approval_id)?;
        if resolved {
            Ok(())
        } else {
            Err(not_pending())
        }
    }

    pub fn remove_queued_prompt(&self, session_id: &str, queued_id: &str) -> bool {
        let Some(reclaim) = self.remove_queued_prompt_deferred(session_id, queued_id) else {
            return false;
        };
        reclaim();
        true
    }

    /// 同步撤队并发布新队列。桌面可将返回的附件回收任务移至后台。
    pub fn remove_queued_prompt_deferred(
        &self,
        session_id: &str,
        queued_id: &str,
    ) -> Option<impl FnOnce() + Send + 'static> {
        let mut state = self.inner.state.lock().unwrap();
        let queue = state.queues.get_mut(session_id)?;
        let index = queue
            .iter()
            .position(|(prompt, _)| prompt.id == queued_id)?;
        let (_, pending) = queue.remove(index).unwrap();
        if let Some(active) = state.active.get_mut(session_id) {
            if index < active.requeued_steers {
                active.requeued_steers -= 1;
            }
        }
        self.publish_queue(&mut state, session_id);
        let runtime = self.clone();
        Some(move || runtime.reclaim_attachments(pending.paths))
    }

    /// 重新发送因停止或失败而保留的队首消息。
    pub fn resume_queued_prompt(&self, session_id: &str) -> Result<Option<String>, RuntimeError> {
        let mut state = self.inner.state.lock().unwrap();
        if state.active.contains_key(session_id) {
            return Err(RuntimeError::SessionBusy(session_id.into()));
        }
        self.start_queued_prompt(&mut state, session_id)
    }

    fn prepare_prompt(
        &self,
        state: &RuntimeState,
        session_id: &str,
        images: &mut [ImageAttachment],
    ) -> Result<(Session, Arc<dyn AgentRunner>, Workspace), RuntimeError> {
        let session = state.session(session_id)?;
        let runner = self.runner(&session.runner_id)?;
        if !images.is_empty() && !runner.supports_images() {
            return Err(RuntimeError::ImagesNotSupported(session.runner_id));
        }
        for image in images {
            let invalid = || RuntimeError::InvalidAttachment(image.path.clone());
            let path = std::path::absolute(&image.path).map_err(|_| invalid())?;
            if path.to_str().is_none() || !path.is_file() || fs::File::open(&path).is_err() {
                return Err(invalid());
            }
            image.path = path;
        }
        let workspace = state.workspace(&session.workspace_id)?;
        if canonical_directory(&workspace.path)? != workspace.path {
            return Err(RuntimeError::WorkspacePathChanged(workspace.path));
        }
        Ok((session, runner, workspace))
    }

    fn start_queued_prompt(
        &self,
        state: &mut RuntimeState,
        session_id: &str,
    ) -> Result<Option<String>, RuntimeError> {
        let Some((prompt, files)) = state.queues.get(session_id).and_then(VecDeque::front) else {
            return Ok(None);
        };
        files.check_queued_files(&self.inner.attachments)?;
        let mut prompt = prompt.clone();
        let paths = files.paths.clone();
        // 等待期间工作区或附件可能发生变化，启动时重新检查。
        let (session, runner, workspace) =
            self.prepare_prompt(state, session_id, &mut prompt.images)?;
        let request_id = self.start_request(state, session, runner, workspace, prompt, &paths)?;
        state.queues.get_mut(session_id).unwrap().pop_front();
        self.publish_queue(state, session_id);
        Ok(Some(request_id))
    }

    fn start_request(
        &self,
        state: &mut RuntimeState,
        mut session: Session,
        runner: Arc<dyn AgentRunner>,
        workspace: Workspace,
        prompt: QueuedPrompt,
        paths: &[String],
    ) -> Result<String, RuntimeError> {
        let QueuedPrompt {
            id: request_id,
            session_id,
            sender,
            text,
            images,
            thinking_level,
            service_tier,
        } = prompt;
        let has_thinking_override = thinking_level.is_some();
        let has_service_tier_override = service_tier.is_some();
        let request = RunnerRequest {
            request_id: request_id.clone(),
            session_id: session_id.clone(),
            external_session_id: session.external_session_id.clone(),
            workspace_path: workspace.path,
            access_mode: workspace.access_mode,
            permission_mode: session.permission_mode.unwrap_or(state.permission_mode),
            model: session.model.clone(),
            thinking_level: thinking_level.or_else(|| session.thinking_level.clone()),
            service_tier: service_tier.or_else(|| session.service_tier.clone()),
            prompt: text.clone(),
            images: images.clone(),
            env: state.runner_env.clone(),
        };
        let thinking_level = request.thinking_level.clone();
        let service_tier = request.service_tier.clone();
        let supports_steer = runner.supports_steer();
        let control = Arc::new(RunnerControl::with_previous_usage(
            state.usages.get(&session_id).cloned(),
        ));
        let provider = state.runner_env_provider.clone();
        let worker_control = control.clone();
        let runtime = self.clone();
        #[cfg(test)]
        if state.fail_worker {
            return Err(RuntimeError::Worker(std::io::Error::other(
                "模拟线程创建失败",
            )));
        }
        let (start, ready) = mpsc::channel();
        thread::Builder::new()
            .name("tether-runner".into())
            .spawn(move || {
                if ready.recv().is_ok() {
                    runtime.run_request(&runner, request, provider, &worker_control);
                }
            })
            .map_err(RuntimeError::Worker)?;

        // 在首条 Prompt 写入前固定版本，避免后台线程启动时读到更晚的标题。
        let title_request = if state.title_generation.enabled
            && !session.title_customized
            && !text.trim().is_empty()
            && matches!(state.store.has_prompt(&session_id), Ok(false))
        {
            state
                .store
                .title_revision(&session_id)
                .ok()
                .map(|revision| {
                    let request = TitleGenerationRequest {
                        session_id: Some(session_id.clone()),
                        text: Some(text.clone()),
                        apply: true,
                        ..Default::default()
                    };
                    (request, revision)
                })
        } else {
            None
        };
        session.has_bot_prompt |= is_bot_prompt_sender(&sender);
        let started_at = Instant::now();
        self.record_event(
            &mut state.store,
            &session_id,
            &request_id,
            SessionEventKind::Prompt {
                sender,
                text,
                images,
            },
            Some((session, SessionStatus::Running)),
            None,
            paths,
        )?;
        let baseline = control
            .previous_usage
            .as_ref()
            .and_then(|usage| usage.session_total.as_ref());
        let timing = TurnTiming::new(started_at, baseline);
        state.active.insert(
            session_id,
            ActiveRequest {
                request_id: request_id.clone(),
                workspace_id: workspace.id,
                control,
                pending_question: None,
                approvals: VecDeque::new(),
                supports_steer,
                thinking_level,
                service_tier,
                has_thinking_override,
                has_service_tier_override,
                interrupt_for_steer: false,
                requeued_steers: 0,
                steers: VecDeque::new(),
                usage_updated: false,
                timing,
            },
        );
        let _ = start.send(());
        if let Some((request, revision)) = title_request {
            let runtime = self.clone();
            let _ = thread::Builder::new()
                .name("tether-title".into())
                .spawn(move || {
                    let _ = runtime.generate_title(request, Some(revision));
                });
        }
        Ok(request_id)
    }

    fn publish_queue(&self, state: &mut RuntimeState, session_id: &str) {
        let queued = state.queued_prompts(session_id);
        if queued.is_empty() {
            state.queues.remove(session_id);
        }
        self.inner.bus.publish(RuntimeEvent::QueueUpdated {
            session_id: session_id.into(),
            queued,
        });
    }

    fn requeue_steers(
        &self,
        state: &mut RuntimeState,
        session_id: &str,
        rejected: Option<RunnerSteer>,
    ) -> Result<(), RuntimeError> {
        let active = state.active.get_mut(session_id).unwrap();
        let steers = if let Some(rejected) = rejected {
            let i = active
                .steers
                .iter()
                .position(|(s, _)| s == &rejected)
                .ok_or(RuntimeError::InvalidRunnerEvent)?;
            VecDeque::from([active.steers.remove(i).unwrap()])
        } else {
            // 包含执行器已取走、结束前仍未确认的插话。
            std::mem::take(&mut active.steers)
        };
        if steers.is_empty() {
            return Ok(());
        }
        let queue = state.queues.entry(session_id.into()).or_default();
        for (steer, files) in steers {
            queue.insert(
                active.requeued_steers,
                (
                    QueuedPrompt {
                        id: Uuid::new_v4().to_string(),
                        session_id: session_id.into(),
                        sender: steer.sender,
                        text: steer.prompt,
                        images: steer.images,
                        thinking_level: None,
                        service_tier: None,
                    },
                    files,
                ),
            );
            active.requeued_steers += 1;
        }
        self.publish_queue(state, session_id);
        Ok(())
    }

    /// 返回是否找到了运行中请求。子进程清理后广播最终状态。
    pub fn cancel_request(&self, request_id: &str) -> bool {
        let mut state = self.inner.state.lock().unwrap();
        if let Some(request) = state
            .active
            .values_mut()
            .find(|request| request.request_id == request_id)
        {
            request.stop();
            self.clear_pending_approvals(request);
            true
        } else {
            false
        }
    }

    pub fn cancel_session(&self, session_id: &str) -> bool {
        let mut state = self.inner.state.lock().unwrap();
        if let Some(request) = state.active.get_mut(session_id) {
            request.stop();
            self.clear_pending_approvals(request);
            true
        } else {
            false
        }
    }

    pub fn terminal_handoff_command(&self, session_id: &str) -> Option<String> {
        let (session, workspace) = {
            let state = self.inner.state.lock().unwrap();
            let session = state.session(session_id).ok()?;
            let workspace = state.workspace(&session.workspace_id).ok()?;
            (session, workspace)
        };
        let command = self
            .runner(&session.runner_id)
            .ok()?
            .terminal_handoff_command(session.external_session_id.as_deref()?)?;
        Some(format!(
            "cd {} && {command}",
            shell_quote(workspace.path.to_str()?)
        ))
    }

    fn runner(&self, id: &str) -> Result<Arc<dyn AgentRunner>, RuntimeError> {
        self.inner
            .runners
            .lock()
            .unwrap()
            .get(id)
            .map(|entry| entry.runner.clone())
            .ok_or_else(|| RuntimeError::RunnerNotRegistered(id.into()))
    }

    fn run_request(
        &self,
        runner: &Arc<dyn AgentRunner>,
        mut request: RunnerRequest,
        provider: Option<RunnerEnvProvider>,
        control: &RunnerControl,
    ) {
        let session_id = request.session_id.clone();
        let request_id = request.request_id.clone();
        let cancellation = control.cancellation();
        let result = if cancellation.is_cancelled() {
            Ok(RunnerOutcome::Cancelled)
        } else {
            panic::catch_unwind(AssertUnwindSafe(|| {
                if let Some(provider) = provider {
                    request
                        .env
                        .extend(provider(&session_id).map_err(RunnerError::Runtime)?);
                }
                runner.run_with_control(request, control, &mut |event| {
                    self.on_runner_event(runner, &session_id, &request_id, event)
                        .map_err(|error| RunnerError::Runtime(error.to_string()))
                })
            }))
            .unwrap_or_else(|_| Err(RunnerError::Runtime("Runner 异常退出".into())))
        };

        let mut state = self.inner.state.lock().unwrap();
        self.requeue_steers(&mut state, &session_id, None)
            .expect("无条件归还未确认插话");
        let RuntimeState { active, usages, .. } = &mut *state;
        let active = active.get_mut(&session_id).unwrap();
        let ended_at_ms = active.elapsed_ms();
        let (status, kind) = if cancellation.is_cancelled() {
            (SessionStatus::Cancelled, SessionEventKind::Cancelled)
        } else {
            match result {
                Ok(RunnerOutcome::Completed {
                    summary,
                    changed_files,
                }) => (
                    SessionStatus::Completed,
                    SessionEventKind::Completed {
                        summary,
                        changed_files,
                    },
                ),
                Ok(RunnerOutcome::Cancelled) => {
                    (SessionStatus::Cancelled, SessionEventKind::Cancelled)
                }
                Err(error) => (
                    SessionStatus::Failed,
                    SessionEventKind::Failed {
                        message: error.to_string(),
                    },
                ),
            }
        };
        let save_metrics = status == SessionStatus::Completed
            || (status == SessionStatus::Cancelled && active.timing.first_output_at_ms.is_some());
        let usage = if save_metrics {
            let mut usage = usages.get(&session_id).cloned().unwrap_or_default();
            usage.last_turn_metrics = Some(active.timing.finish(ended_at_ms));
            usage.updated_at_ms = now_ms();
            Some(usage)
        } else {
            active.usage_updated.then(|| usages[&session_id].clone())
        };
        self.clear_pending_question(active);
        self.clear_pending_approvals(active);
        let result = state.session(&session_id).and_then(|session| {
            self.record_event(
                &mut state.store,
                &session_id,
                &request_id,
                kind,
                Some((session, status)),
                usage.as_ref(),
                &[],
            )
        });
        let active = state.active.remove(&session_id).unwrap();
        if let Err(error) = result {
            self.inner
                .bus
                .publish(RuntimeEvent::RequestPersistenceFailed {
                    session_id,
                    request_id,
                    message: error.to_string(),
                });
            return;
        }
        if let Some(usage) = usage.filter(|_| save_metrics) {
            state.usages.insert(session_id.clone(), usage.clone());
            self.inner.bus.publish(RuntimeEvent::UsageUpdated {
                session_id: session_id.clone(),
                usage,
            });
        }
        let advance_queue = match status {
            SessionStatus::Completed => true,
            SessionStatus::Cancelled => {
                active.interrupt_for_steer
                    || (!cancellation.is_cancelled() && active.requeued_steers > 0)
            }
            _ => false,
        };
        if advance_queue {
            if let Err(error) = self.start_queued_prompt(&mut state, &session_id) {
                self.inner.bus.publish(RuntimeEvent::QueueStartFailed {
                    session_id,
                    message: error.to_string(),
                });
            }
        }
    }

    fn on_runner_event(
        &self,
        runner: &Arc<dyn AgentRunner>,
        session_id: &str,
        request_id: &str,
        event: RunnerEvent,
    ) -> Result<(), RuntimeError> {
        let mut state = self.inner.state.lock().unwrap();
        // 心跳与可见进展共用节流窗口，重复快照也代表执行器仍在工作。
        let activity = |active: &mut ActiveRequest| {
            let now = Instant::now();
            if active
                .timing
                .last_activity
                .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(5))
            {
                active.timing.last_activity = Some(now);
                self.inner.bus.publish(RuntimeEvent::SessionActivity {
                    session_id: session_id.into(),
                    request_id: request_id.into(),
                });
            }
        };
        let event = match event {
            RunnerEvent::Activity => {
                activity(state.active.get_mut(session_id).unwrap());
                return Ok(());
            }
            RunnerEvent::TurnDispatched => {
                let active = state.active.get_mut(session_id).unwrap();
                active.timing.dispatch(active.elapsed_ms());
                return Ok(());
            }
            RunnerEvent::UsageUpdated(usage) => {
                let mut usage = *usage;
                let active = state.active.get_mut(session_id).unwrap();
                active.timing.last_activity = Some(Instant::now());
                active.usage_updated = true;
                active.timing.observe_usage(&usage);
                usage.last_turn_metrics = state
                    .usages
                    .get(session_id)
                    .and_then(|previous| previous.last_turn_metrics.clone());
                state.usages.insert(session_id.into(), usage.clone());
                self.inner.bus.publish(RuntimeEvent::UsageUpdated {
                    session_id: session_id.into(),
                    usage,
                });
                return Ok(());
            }
            RunnerEvent::AccountUpdated(mut account) => {
                let mut registry = self.inner.runners.lock().unwrap();
                if let Some(entry) = registry
                    .get_mut(&account.runner_id)
                    .filter(|entry| Arc::ptr_eq(&entry.runner, runner))
                    .map(|entry| &mut entry.account)
                {
                    if account.state == AccountState::Ok && entry.info.state == AccountState::Ok {
                        account.plan = account.plan.or_else(|| entry.info.plan.clone());
                        for previous in &entry.info.limits {
                            if let Some(current) = account
                                .limits
                                .iter_mut()
                                .find(|limit| limit.id == previous.id)
                            {
                                current.window_minutes =
                                    current.window_minutes.or(previous.window_minutes);
                                current.resets_at_ms =
                                    current.resets_at_ms.or(previous.resets_at_ms);
                            } else {
                                account.limits.push(previous.clone());
                            }
                        }
                    }
                    entry.info = account.clone();
                    self.inner
                        .bus
                        .publish(RuntimeEvent::AccountUpdated(account));
                }
                return Ok(());
            }
            RunnerEvent::SteerRejected(steer) => {
                self.requeue_steers(&mut state, session_id, Some(steer))?;
                return Ok(());
            }
            RunnerEvent::QuestionRequested(request) => {
                self.promote_session(&state.store, session_id)?;
                let active = state.active.get_mut(session_id).unwrap();
                let question = PendingUserQuestion {
                    question_id: request.question_id,
                    session_id: session_id.into(),
                    request_id: request_id.into(),
                    message: request.message,
                    questions: request.questions,
                };
                active.pending_question = Some(question.clone());
                active.update_pause(active.elapsed_ms());
                self.inner.bus.publish(RuntimeEvent::QuestionUpdated {
                    session_id: session_id.into(),
                    question: Some(question),
                });
                return Ok(());
            }
            RunnerEvent::QuestionResolved { question_id } => {
                let active = state.active.get_mut(session_id).unwrap();
                if active.has_pending_question(&question_id) {
                    self.clear_pending_question(active);
                }
                return Ok(());
            }
            RunnerEvent::ApprovalRequested(request) => {
                let RuntimeState { active, store, .. } = &mut *state;
                let active = active.get_mut(session_id).unwrap();
                if !active.control.cancellation().is_cancelled() {
                    let approval = PendingApproval {
                        approval_id: request.approval_id,
                        session_id: session_id.into(),
                        request_id: request_id.into(),
                        title: request.title,
                        detail: request.detail,
                        options: request.options,
                    };
                    if active.approvals.is_empty() {
                        self.promote_session(store, session_id)?;
                        self.inner.bus.publish(RuntimeEvent::ApprovalUpdated {
                            session_id: session_id.into(),
                            approval: Some(approval.clone()),
                        });
                    }
                    active.approvals.push_back(approval);
                    active.update_pause(active.elapsed_ms());
                }
                return Ok(());
            }
            RunnerEvent::ApprovalResolved { approval_id } => {
                let RuntimeState { active, store, .. } = &mut *state;
                let active = active.get_mut(session_id).unwrap();
                self.remove_approval(store, active, session_id, &approval_id)?;
                return Ok(());
            }
            RunnerEvent::Progress(
                mut kind @ (SessionEventKind::Plan { .. }
                | SessionEventKind::ThoughtDelta { .. }
                | SessionEventKind::AssistantDelta { .. }
                | SessionEventKind::ToolCall { .. }),
            ) => {
                let active = state.active.get_mut(session_id).unwrap();
                if !active.timing.budget.accept(&mut kind) {
                    activity(active);
                    return Ok(());
                }
                active.timing.last_activity = Some(Instant::now());
                active.observe_progress(&kind, active.elapsed_ms());
                return self.record_event(
                    &mut state.store,
                    session_id,
                    request_id,
                    kind,
                    None,
                    None,
                    &[],
                );
            }
            event => event,
        };
        let mut session = state.session(session_id)?;
        // 运行时只回填缺失选项，保留会话已选定的参数。
        match event {
            RunnerEvent::SteerAccepted(steer) => {
                let mark_bot = !session.has_bot_prompt && is_bot_prompt_sender(&steer.sender);
                session.has_bot_prompt |= mark_bot;
                let RuntimeState { active, store, .. } = &mut *state;
                let steers = &mut active.get_mut(session_id).unwrap().steers;
                let i = steers
                    .iter()
                    .position(|(s, _)| s == &steer)
                    .ok_or(RuntimeError::InvalidRunnerEvent)?;
                self.record_event(
                    store,
                    session_id,
                    request_id,
                    SessionEventKind::Prompt {
                        sender: steer.sender,
                        text: steer.prompt,
                        images: steer.images,
                    },
                    mark_bot.then_some((session, SessionStatus::Running)),
                    None,
                    &steers[i].1.paths,
                )?;
                steers.remove(i);
                return Ok(());
            }
            RunnerEvent::ExternalSessionId(id) if !id.is_empty() => {
                if session.external_session_id.as_deref() == Some(&id) {
                    return Ok(());
                }
                session.external_session_id = Some(id);
            }
            RunnerEvent::ResolvedOptions {
                model,
                thinking_level,
                service_tier,
            } => {
                let active = &state.active[session_id];
                let model = model.filter(|_| session.model.is_none());
                let thinking_level = thinking_level
                    .filter(|_| session.thinking_level.is_none() && !active.has_thinking_override);
                let service_tier = normalize_selection(service_tier).filter(|_| {
                    session.service_tier.is_none() && !active.has_service_tier_override
                });
                if model.is_none() && thinking_level.is_none() && service_tier.is_none() {
                    return Ok(());
                }
                session.model = model.or(session.model);
                session.thinking_level = thinking_level.or(session.thinking_level);
                session.service_tier = service_tier.or(session.service_tier);
            }
            _ => return Err(RuntimeError::InvalidRunnerEvent),
        }
        state.store.update_session(&session)?;
        self.inner
            .bus
            .publish(RuntimeEvent::SessionUpserted(session));
        Ok(())
    }

    fn clear_pending_question(&self, active: &mut ActiveRequest) {
        if let Some(question) = active.pending_question.take() {
            active.control.clear_question(&question.question_id);
            active.update_pause(active.elapsed_ms());
            self.inner.bus.publish(RuntimeEvent::QuestionUpdated {
                session_id: question.session_id,
                question: None,
            });
        }
    }

    fn remove_approval(
        &self,
        store: &SqliteStore,
        active: &mut ActiveRequest,
        session_id: &str,
        approval_id: &str,
    ) -> Result<(), RuntimeError> {
        let Some(index) = active
            .approvals
            .iter()
            .position(|approval| approval.approval_id == approval_id)
        else {
            return Ok(());
        };
        active.approvals.remove(index);
        active.control.clear_approval(approval_id);
        active.update_pause(active.elapsed_ms());
        if index == 0 {
            let approval = active.approvals.front().cloned();
            let promotion = approval
                .as_ref()
                .map(|_| self.promote_session(store, session_id))
                .transpose();
            self.inner.bus.publish(RuntimeEvent::ApprovalUpdated {
                session_id: session_id.into(),
                approval,
            });
            promotion?;
        }
        Ok(())
    }

    fn promote_session(&self, store: &SqliteStore, session_id: &str) -> Result<(), RuntimeError> {
        let mut session = store
            .get_session(session_id)?
            .ok_or_else(|| RuntimeError::SessionNotFound(session_id.into()))?;
        session.last_attention_at_ms =
            Some(store.next_attention_at_ms(&session.workspace_id, now_ms())?);
        store.update_session(&session)?;
        self.inner
            .bus
            .publish(RuntimeEvent::SessionUpserted(session));
        Ok(())
    }

    fn clear_pending_approvals(&self, active: &mut ActiveRequest) {
        if let Some(first) = active.approvals.pop_front() {
            active.control.clear_approval(&first.approval_id);
            for approval in active.approvals.drain(..) {
                active.control.clear_approval(&approval.approval_id);
            }
            active.update_pause(active.elapsed_ms());
            self.inner.bus.publish(RuntimeEvent::ApprovalUpdated {
                session_id: first.session_id,
                approval: None,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record_event(
        &self,
        store: &mut SqliteStore,
        session_id: &str,
        request_id: &str,
        kind: SessionEventKind,
        session_update: Option<(Session, SessionStatus)>,
        usage: Option<&SessionUsage>,
        paths: &[String],
    ) -> Result<(), RuntimeError> {
        let timestamp_ms = now_ms();
        let event = SessionEvent {
            id: Uuid::new_v4().to_string(),
            session_id: session_id.into(),
            request_id: Some(request_id.into()),
            timestamp_ms,
            kind,
        };
        let session = if let Some((mut session, status)) = session_update {
            if matches!(
                status,
                SessionStatus::Completed | SessionStatus::Failed | SessionStatus::Cancelled
            ) {
                session.updated_at_ms = timestamp_ms.max(session.updated_at_ms);
            }
            if matches!(status, SessionStatus::Completed | SessionStatus::Failed) {
                session.last_attention_at_ms =
                    Some(store.next_attention_at_ms(&session.workspace_id, timestamp_ms)?);
            }
            session.status = status;
            store.record_event(&session, &event, usage, paths)?;
            Some(session)
        } else {
            store.append_with_attachments(&event, paths)?;
            None
        };
        self.inner
            .bus
            .publish(RuntimeEvent::SessionEventAppended(event));
        if let Some(session) = session {
            self.inner
                .bus
                .publish(RuntimeEvent::SessionUpserted(session));
        }
        Ok(())
    }
}

impl ActiveRequest {
    fn elapsed_ms(&self) -> u64 {
        let end = self
            .control
            .turn_ended_at
            .get()
            .copied()
            .unwrap_or_else(Instant::now);
        end.duration_since(self.timing.started_at).as_millis() as u64
    }

    fn observe_progress(&mut self, kind: &SessionEventKind, elapsed_ms: u64) {
        let timing = &mut self.timing;
        match kind {
            SessionEventKind::AssistantDelta { text } if !text.is_empty() => {
                timing.first_text_at_ms.get_or_insert(elapsed_ms);
            }
            SessionEventKind::ThoughtDelta { text } if !text.is_empty() => {}
            SessionEventKind::Plan { .. } => {}
            SessionEventKind::ToolCall {
                tool_name,
                ok,
                call_id,
                status,
                ..
            } => {
                if let Some(id) = call_id.as_ref().filter(|s| !s.is_empty()) {
                    let first = timing.seen_ids.insert(id.clone());
                    if first {
                        timing.tool_calls += 1;
                    }
                    if status.map_or(*ok, crate::ToolCallStatus::ok).is_some() {
                        timing.active_ids.remove(id);
                    } else if first {
                        timing.active_ids.insert(id.clone());
                    }
                } else if ok.is_none() {
                    *timing.active_tools.entry(tool_name.clone()).or_default() += 1;
                    timing.tool_calls += 1;
                } else if let Some(active) = timing.active_tools.get_mut(tool_name) {
                    *active -= 1;
                    if *active == 0 {
                        timing.active_tools.remove(tool_name);
                    }
                } else {
                    // 只上报终态的执行器也应计入调用次数。
                    timing.tool_calls += 1;
                }
                self.update_pause(elapsed_ms);
            }
            _ => return,
        }
        self.timing.first_output_at_ms.get_or_insert(elapsed_ms);
    }

    fn update_pause(&mut self, elapsed_ms: u64) {
        let blocked = !self.timing.active_ids.is_empty()
            || !self.timing.active_tools.is_empty()
            || self.pending_question.is_some()
            || !self.approvals.is_empty();
        if blocked {
            self.timing.pause_started_at_ms.get_or_insert(elapsed_ms);
        } else {
            let (total, post_first_output) = self.timing.open_pause_duration(elapsed_ms);
            self.timing.tool_and_wait_ms += total;
            self.timing.post_first_output_pause_ms += post_first_output;
            self.timing.pause_started_at_ms = None;
        }
    }

    fn has_pending_question(&self, question_id: &str) -> bool {
        self.pending_question
            .as_ref()
            .is_some_and(|question| question.question_id == question_id)
    }

    fn stop(&mut self) {
        self.interrupt_for_steer = false;
        self.control.cancellation().cancel();
    }
}

impl TurnTiming {
    fn new(started_at: Instant, baseline: Option<&TokenBreakdown>) -> Self {
        Self {
            started_at,
            last_activity: None,
            dispatched_at_ms: None,
            first_output_at_ms: None,
            first_text_at_ms: None,
            active_tools: HashMap::new(),
            active_ids: HashSet::new(),
            seen_ids: HashSet::new(),
            budget: Default::default(),
            tool_calls: 0,
            pause_started_at_ms: None,
            tool_and_wait_ms: 0,
            post_first_output_pause_ms: 0,
            output_tokens: TurnTokenCount {
                baseline_total: baseline.and_then(TokenBreakdown::effective_output_tokens),
                ..Default::default()
            },
            reasoning_tokens: TurnTokenCount {
                baseline_total: baseline.and_then(|tokens| tokens.reasoning_tokens),
                ..Default::default()
            },
        }
    }

    fn observe_usage(&mut self, usage: &SessionUsage) {
        let total = usage.session_total.as_ref();
        let last = usage.last_turn.as_ref();
        self.output_tokens.observe(
            total.and_then(TokenBreakdown::effective_output_tokens),
            last.and_then(TokenBreakdown::effective_output_tokens),
        );
        self.reasoning_tokens.observe(
            total.and_then(|tokens| tokens.reasoning_tokens),
            last.and_then(|tokens| tokens.reasoning_tokens),
        );
    }

    fn dispatch(&mut self, elapsed_ms: u64) {
        if self.dispatched_at_ms.is_none() {
            self.dispatched_at_ms = Some(elapsed_ms);
            self.tool_and_wait_ms = 0;
            self.post_first_output_pause_ms = 0;
        }
    }

    fn open_pause_duration(&self, end_ms: u64) -> (u64, u64) {
        let Some(start_ms) = self.pause_started_at_ms else {
            return (0, 0);
        };
        let start_ms = start_ms.max(self.dispatched_at_ms.unwrap_or_default());
        let total = end_ms.saturating_sub(start_ms);
        let post_first_output = self
            .first_output_at_ms
            .map_or(0, |first_ms| end_ms.saturating_sub(start_ms.max(first_ms)));
        (total, post_first_output)
    }

    fn finish(&self, ended_at_ms: u64) -> TurnMetrics {
        let start_ms = self.dispatched_at_ms.unwrap_or_default();
        let (open_pause_ms, open_post_first_output_ms) = self.open_pause_duration(ended_at_ms);
        let generation_ms = self.first_output_at_ms.map(|first_ms| {
            ended_at_ms
                .saturating_sub(first_ms.max(start_ms))
                .saturating_sub(self.post_first_output_pause_ms + open_post_first_output_ms)
        });
        let output_tokens = self
            .output_tokens
            .accumulated
            .or(self.output_tokens.last_reported);
        let reasoning_tokens = self
            .reasoning_tokens
            .accumulated
            .or(self.reasoning_tokens.last_reported);
        let output_tps = generation_ms
            .filter(|ms| *ms >= 50)
            .zip(output_tokens.filter(|tokens| *tokens > 0))
            .map(|(ms, tokens)| tokens as f64 * 1_000.0 / ms as f64);
        TurnMetrics {
            ttft_ms: self
                .first_output_at_ms
                .map(|ms| ms.saturating_sub(start_ms)),
            first_text_ms: self.first_text_at_ms.map(|ms| ms.saturating_sub(start_ms)),
            duration_ms: Some(ended_at_ms.saturating_sub(start_ms)),
            generation_ms,
            tool_and_wait_ms: Some(self.tool_and_wait_ms + open_pause_ms),
            startup_ms: self.dispatched_at_ms,
            output_tps,
            output_tokens,
            reasoning_tokens,
            tool_calls: Some(self.tool_calls),
        }
    }
}

impl TurnTokenCount {
    fn observe(&mut self, total: Option<u64>, last: Option<u64>) {
        let Some(total) = total else {
            self.last_reported = last.or(self.last_reported);
            return;
        };
        let increment = if let Some(previous) = self.turn_last_total {
            let Some(increment) = total.checked_sub(previous) else {
                return;
            };
            Some(increment)
        } else {
            if self.baseline_total == Some(total) {
                return;
            }
            // 本地基线可能落后于执行器，例如用户在系统终端续聊后。
            last.or_else(|| total.checked_sub(self.baseline_total?))
        };
        self.turn_last_total = Some(total);
        if let Some(increment) = increment {
            self.accumulated = Some(
                self.accumulated
                    .unwrap_or_default()
                    .saturating_add(increment),
            );
        }
    }
}

impl RuntimeState {
    fn queued_prompts(&self, session_id: &str) -> Vec<QueuedPrompt> {
        self.queues
            .get(session_id)
            .into_iter()
            .flatten()
            .map(|(prompt, _)| prompt.clone())
            .collect()
    }

    fn session(&self, id: &str) -> Result<Session, RuntimeError> {
        self.store
            .get_session(id)?
            .ok_or_else(|| RuntimeError::SessionNotFound(id.into()))
    }

    fn workspace(&self, id: &str) -> Result<Workspace, RuntimeError> {
        self.store
            .get_workspace(id)?
            .ok_or_else(|| RuntimeError::WorkspaceNotFound(id.into()))
    }

    fn ensure_workspace_group(&self, id: Option<&str>) -> Result<(), RuntimeError> {
        if let Some(id) = id {
            if !self.store.contains_workspace_group(id)? {
                return Err(RuntimeError::WorkspaceGroupNotFound(id.into()));
            }
        }
        Ok(())
    }

    fn ensure_workspace_idle(&self, id: &str) -> Result<(), RuntimeError> {
        if self
            .active
            .values()
            .any(|request| request.workspace_id == id)
        {
            return Err(RuntimeError::WorkspaceBusy(id.into()));
        }
        Ok(())
    }
}

fn workspace_group_name(name: &str) -> Result<&str, RuntimeError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(RuntimeError::EmptyWorkspaceGroupName);
    }
    Ok(name)
}

fn ensure_workspace_order(requested: &[String], current: &[String]) -> Result<(), RuntimeError> {
    if requested.len() != current.len()
        || requested.iter().collect::<HashSet<_>>() != current.iter().collect::<HashSet<_>>()
    {
        return Err(RuntimeError::InvalidWorkspaceOrder);
    }
    Ok(())
}

fn canonical_directory(path: &Path) -> Result<PathBuf, RuntimeError> {
    let path = fs::canonicalize(path).map_err(|source| RuntimeError::WorkspacePath {
        path: path.into(),
        source,
    })?;
    if !path.is_dir() {
        return Err(RuntimeError::NotDirectory(path));
    }
    Ok(path)
}
