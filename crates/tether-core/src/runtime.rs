use crate::{
    is_local_prompt_sender,
    runners::{shell_quote, AgyRunner, CodexRunner},
    storage::now_ms,
    AccessMode, AgentRunner, CancellationToken, EventBus, ImageAttachment, RunnerBrand,
    RunnerError, RunnerEvent, RunnerInfo, RunnerOutcome, RunnerRequest, RuntimeEvent, Session,
    SessionEvent, SessionEventKind, SessionOrigin, SessionStatus, SqliteStore, StoreError,
    Workspace,
};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    thread,
};
use thiserror::Error;
use uuid::Uuid;

#[cfg(test)]
mod tests;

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
    #[error("工作区有运行中的请求，请先取消: {0}")]
    WorkspaceBusy(String),
    #[error("Runner 未注册: {0}")]
    RunnerNotRegistered(String),
    #[error("会话不存在: {0}")]
    SessionNotFound(String),
    #[error("会话已有运行中的请求: {0}")]
    SessionBusy(String),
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

/// Tether 会话引擎。界面和大脑适配器共享同一个运行时的克隆。
#[derive(Clone)]
pub struct TetherRuntime {
    inner: Arc<RuntimeInner>,
}

struct RuntimeInner {
    state: Mutex<RuntimeState>,
    runners: Mutex<BTreeMap<&'static str, Arc<dyn AgentRunner>>>,
    bus: EventBus,
}

struct RuntimeState {
    store: SqliteStore,
    active: HashMap<String, ActiveRequest>,
}

struct ActiveRequest {
    request_id: String,
    workspace_id: String,
    cancellation: CancellationToken,
}

impl TetherRuntime {
    /// 从数据库恢复会话，启动时将遗留的运行会话标记为已取消。
    pub fn new(store: SqliteStore) -> Result<Self, RuntimeError> {
        store.recover_interrupted_sessions()?;
        Ok(Self {
            inner: Arc::new(RuntimeInner {
                state: Mutex::new(RuntimeState {
                    store,
                    active: HashMap::new(),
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
        let id = runner.id();
        self.inner.runners.lock().unwrap().insert(id, runner);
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
            .filter_map(|(&id, runner)| runner.brand().map(|brand| (id.into(), brand)))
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
            .cloned()
            .collect();
        let info: Vec<_> = runners.iter().map(|runner| runner.detect()).collect();
        self.inner
            .bus
            .publish(RuntimeEvent::RunnerListUpdated(info.clone()));
        info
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
        };
        state.store.create_workspace(&workspace)?;
        self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
        Ok(workspace)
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

    /// 删除工作区和它在 Tether 中的会话及时间线。运行中的请求需先结束。
    pub fn remove_workspace(&self, id: &str) -> Result<(), RuntimeError> {
        let state = self.inner.state.lock().unwrap();
        state.ensure_workspace_idle(id)?;
        if !state.store.remove_workspace(id)? {
            return Err(RuntimeError::WorkspaceNotFound(id.into()));
        }
        self.inner.bus.publish(RuntimeEvent::WorkspaceChanged);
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
        self.runner(runner_id)?;
        let state = self.inner.state.lock().unwrap();
        state.workspace(workspace_id)?;
        let now = now_ms();
        let session = Session {
            id: Uuid::new_v4().to_string(),
            title: title.into(),
            workspace_id: workspace_id.into(),
            runner_id: runner_id.into(),
            has_brain_prompt: matches!(origin, SessionOrigin::Brain { .. }),
            origin,
            status: SessionStatus::Idle,
            external_session_id: None,
            model,
            thinking_level,
            unread: false,
            created_at_ms: now,
            updated_at_ms: now,
        };
        state.store.create_session(&session)?;
        self.inner
            .bus
            .publish(RuntimeEvent::SessionUpserted(session.clone()));
        Ok(session)
    }

    pub fn list_sessions(&self) -> Result<Vec<Session>, RuntimeError> {
        Ok(self.inner.state.lock().unwrap().store.list_sessions(None)?)
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>, RuntimeError> {
        Ok(self.inner.state.lock().unwrap().store.get_session(id)?)
    }

    /// 删除 Tether 中的会话及其时间线。运行中的请求需先结束。
    pub fn delete_session(&self, session_id: &str) -> Result<(), RuntimeError> {
        let state = self.inner.state.lock().unwrap();
        let session = state.session(session_id)?;
        if state.active.contains_key(session_id) || session.status == SessionStatus::Running {
            return Err(RuntimeError::SessionBusy(session_id.into()));
        }
        if !state.store.delete_session(session_id)? {
            return Err(RuntimeError::SessionNotFound(session_id.into()));
        }
        self.inner
            .bus
            .publish(RuntimeEvent::SessionDeleted(session_id.into()));
        Ok(())
    }

    pub fn update_session_options(
        &self,
        session_id: &str,
        model: Option<String>,
        thinking_level: Option<String>,
    ) -> Result<Session, RuntimeError> {
        let state = self.inner.state.lock().unwrap();
        let mut session = state.session(session_id)?;
        if state.active.contains_key(session_id) || session.status == SessionStatus::Running {
            return Err(RuntimeError::SessionBusy(session_id.into()));
        }
        session.model = model.filter(|value| !value.trim().is_empty());
        session.thinking_level = thinking_level.filter(|value| !value.trim().is_empty());
        state.store.update_session(&session)?;
        self.inner
            .bus
            .publish(RuntimeEvent::SessionUpserted(session.clone()));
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
        mut images: Vec<ImageAttachment>,
    ) -> Result<String, RuntimeError> {
        let prompt = prompt.into();
        if prompt.trim().is_empty() && images.is_empty() {
            return Err(RuntimeError::EmptyPrompt);
        }
        let mut state = self.inner.state.lock().unwrap();
        if state.active.contains_key(session_id) {
            return Err(RuntimeError::SessionBusy(session_id.into()));
        }
        let mut session = state.session(session_id)?;
        let runner = self.runner(&session.runner_id)?;
        if !images.is_empty() && !runner.supports_images() {
            return Err(RuntimeError::ImagesNotSupported(session.runner_id));
        }
        for image in &mut images {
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
        let request_id = Uuid::new_v4().to_string();
        let request = RunnerRequest {
            request_id: request_id.clone(),
            session_id: session_id.into(),
            external_session_id: session.external_session_id.clone(),
            workspace_path: workspace.path,
            access_mode: workspace.access_mode,
            model: session.model.clone(),
            thinking_level: session.thinking_level.clone(),
            prompt: prompt.clone(),
            images: images.clone(),
        };
        let cancellation = CancellationToken::default();
        let worker_cancellation = cancellation.clone();
        let runtime = self.clone();
        let (start, ready) = mpsc::channel();
        thread::Builder::new()
            .name("tether-runner".into())
            .spawn(move || {
                if ready.recv().is_ok() {
                    runtime.run_request(runner.as_ref(), request, &worker_cancellation);
                }
            })
            .map_err(RuntimeError::Worker)?;

        let sender = sender.into();
        session.has_brain_prompt |= !is_local_prompt_sender(&sender);
        self.record_event(
            &mut state.store,
            session,
            &request_id,
            SessionEventKind::Prompt {
                sender,
                text: prompt,
                images,
            },
            Some(SessionStatus::Running),
        )?;
        state.active.insert(
            session_id.into(),
            ActiveRequest {
                request_id: request_id.clone(),
                workspace_id: workspace.id,
                cancellation,
            },
        );
        let _ = start.send(());
        Ok(request_id)
    }

    /// 返回是否找到了运行中请求。子进程清理后广播最终状态。
    pub fn cancel_request(&self, request_id: &str) -> bool {
        let state = self.inner.state.lock().unwrap();
        if let Some(request) = state
            .active
            .values()
            .find(|request| request.request_id == request_id)
        {
            request.cancellation.cancel();
            true
        } else {
            false
        }
    }

    pub fn cancel_session(&self, session_id: &str) -> bool {
        let state = self.inner.state.lock().unwrap();
        if let Some(request) = state.active.get(session_id) {
            request.cancellation.cancel();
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
            .cloned()
            .ok_or_else(|| RuntimeError::RunnerNotRegistered(id.into()))
    }

    fn run_request(
        &self,
        runner: &dyn AgentRunner,
        request: RunnerRequest,
        cancellation: &CancellationToken,
    ) {
        let session_id = request.session_id.clone();
        let request_id = request.request_id.clone();
        let result = if cancellation.is_cancelled() {
            Ok(RunnerOutcome::Cancelled)
        } else {
            panic::catch_unwind(AssertUnwindSafe(|| {
                runner.run(request, cancellation, &mut |event| {
                    self.on_runner_event(&session_id, &request_id, event)
                        .map_err(|error| RunnerError::Runtime(error.to_string()))
                })
            }))
            .unwrap_or_else(|_| Err(RunnerError::Runtime("Runner 异常退出".into())))
        };

        let mut state = self.inner.state.lock().unwrap();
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
        let result = state.session(&session_id).and_then(|session| {
            self.record_event(&mut state.store, session, &request_id, kind, Some(status))
        });
        state.active.remove(&session_id);
        if let Err(error) = result {
            self.inner
                .bus
                .publish(RuntimeEvent::RequestPersistenceFailed {
                    session_id,
                    request_id,
                    message: error.to_string(),
                });
        }
    }

    fn on_runner_event(
        &self,
        session_id: &str,
        request_id: &str,
        event: RunnerEvent,
    ) -> Result<(), RuntimeError> {
        let mut state = self.inner.state.lock().unwrap();
        let mut session = state.session(session_id)?;
        // 运行时只回填缺失选项，保留会话已选定的参数。
        match event {
            RunnerEvent::ExternalSessionId(id) if !id.is_empty() => {
                if session.external_session_id.as_deref() == Some(&id) {
                    return Ok(());
                }
                session.external_session_id = Some(id);
            }
            RunnerEvent::ResolvedOptions {
                model,
                thinking_level,
            } => {
                let model = model.filter(|_| session.model.is_none());
                let thinking_level = thinking_level.filter(|_| session.thinking_level.is_none());
                if model.is_none() && thinking_level.is_none() {
                    return Ok(());
                }
                session.model = model.or(session.model);
                session.thinking_level = thinking_level.or(session.thinking_level);
            }
            RunnerEvent::Progress(
                kind @ (SessionEventKind::ThoughtDelta { .. }
                | SessionEventKind::AssistantDelta { .. }
                | SessionEventKind::ToolCall { .. }),
            ) => return self.record_event(&mut state.store, session, request_id, kind, None),
            _ => return Err(RuntimeError::InvalidRunnerEvent),
        }
        state.store.update_session(&session)?;
        self.inner
            .bus
            .publish(RuntimeEvent::SessionUpserted(session));
        Ok(())
    }

    fn record_event(
        &self,
        store: &mut SqliteStore,
        mut session: Session,
        request_id: &str,
        kind: SessionEventKind,
        status: Option<SessionStatus>,
    ) -> Result<(), RuntimeError> {
        let timestamp_ms = now_ms();
        let event = SessionEvent {
            id: Uuid::new_v4().to_string(),
            session_id: session.id.clone(),
            request_id: Some(request_id.into()),
            timestamp_ms,
            kind,
        };
        if let Some(status) = status {
            if matches!(
                status,
                SessionStatus::Completed | SessionStatus::Failed | SessionStatus::Cancelled
            ) {
                session.updated_at_ms = timestamp_ms.max(session.updated_at_ms);
            }
            session.status = status;
            store.record_event(&session, &event)?;
        } else {
            store.append_event(&event)?;
        }
        self.inner
            .bus
            .publish(RuntimeEvent::SessionEventAppended(event));
        if status.is_some() {
            self.inner
                .bus
                .publish(RuntimeEvent::SessionUpserted(session));
        }
        Ok(())
    }
}

impl RuntimeState {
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
