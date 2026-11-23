use crate::BrainError;
use axum::{
    extract::{Request, State},
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    Router,
};
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig},
    schemars,
    service::{NotificationContext, RequestContext},
    tool, tool_handler, tool_router,
    transport::streamable_http_server::{
        session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
    },
    ErrorData, RoleServer, ServerHandler,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    time::Duration,
};
use subtle::ConstantTimeEq;
use tether_core::{
    RuntimeError, RuntimeEvent, Session, SessionEvent, SessionEventKind, SessionOrigin,
    SessionStatus, TetherRuntime,
};
use tokio::{
    net::TcpListener,
    sync::broadcast,
    task::{AbortHandle, JoinHandle},
};
use tokio_util::sync::CancellationToken;

#[cfg(test)]
pub(crate) mod tests;

const RECENT_REQUESTS: usize = 128;
type ToolResult = Result<CallToolResult, ErrorData>;
type EventCallback = Arc<dyn Fn(&SessionEvent) -> Result<(), BrainError> + Send + Sync>;

pub struct McpServerOptions {
    pub brain_id: String,
    pub port: u16,
    pub bearer_token: Option<String>,
    /// GET 或 POST 通过校验并获得成功响应时触发。
    pub on_request: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 适配器可接管终态推送，并使用 notifications 向活跃的 MCP 会话投递。
    pub on_event: Option<EventCallback>,
    pub notifications: McpNotifications,
}

impl McpServerOptions {
    pub fn new(brain_id: impl Into<String>, port: u16) -> Self {
        Self {
            brain_id: brain_id.into(),
            port,
            bearer_token: None,
            on_request: None,
            on_event: None,
            notifications: McpNotifications::default(),
        }
    }
}

#[derive(Clone)]
pub struct McpNotifications(broadcast::Sender<RequestUpdate>);

impl Default for McpNotifications {
    fn default() -> Self {
        Self(broadcast::channel(RECENT_REQUESTS).0)
    }
}

impl McpNotifications {
    pub fn publish(&self, event: &SessionEvent) {
        if let Some(update) = RequestUpdate::from_event(event) {
            let _ = self.0.send(update);
        }
    }
}

pub struct McpServer {
    address: SocketAddr,
    stop: CancellationToken,
    http: JoinHandle<io::Result<()>>,
    events: JoinHandle<()>,
}

impl McpServer {
    pub async fn start(
        runtime: Arc<TetherRuntime>,
        options: McpServerOptions,
    ) -> Result<Self, BrainError> {
        if options.bearer_token.as_deref().is_some_and(|token| {
            token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic())
        }) {
            return Err(BrainError::InvalidConfig(
                "MCP Bearer Token 格式不正确".into(),
            ));
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, options.port))
            .await
            .map_err(http_error)?;
        let address = listener.local_addr().map_err(http_error)?;
        let stop = CancellationToken::new();
        let state = Arc::new(McpState {
            runtime,
            brain_id: options.brain_id,
            notifications: options.notifications,
            recent: Mutex::default(),
        });
        let handlers = state.clone();
        let service = StreamableHttpService::new(
            move || {
                Ok(TetherMcp {
                    state: handlers.clone(),
                    tool_router: TetherMcp::tool_router(),
                    notification_task: OnceLock::new(),
                    notify_info: Arc::new(AtomicBool::new(true)),
                })
            },
            Arc::new(LocalSessionManager::default()),
            StreamableHttpServerConfig::default()
                .with_cancellation_token(stop.child_token())
                .with_json_response(true)
                .with_allowed_origins([
                    format!("http://{address}"),
                    format!("http://localhost:{}", address.port()),
                ]),
        );
        let router = Router::new().route_service("/mcp", service).route_layer(
            middleware::from_fn_with_state(
                RequestPolicy {
                    bearer_token: options.bearer_token.map(Arc::<str>::from),
                    on_request: options.on_request,
                },
                authorize_and_observe,
            ),
        );
        let receiver = state.runtime.subscribe();
        let events_stop = stop.clone();
        let events = tokio::task::spawn_blocking(move || {
            state.forward_events(receiver, &events_stop, options.on_event.as_ref());
        });
        let http_stop = stop.clone();
        let http = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(http_stop.cancelled_owned())
                .await
        });
        Ok(Self {
            address,
            stop,
            http,
            events,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.address
    }

    pub fn endpoint(&self) -> String {
        format!("http://{}/mcp", self.address)
    }

    pub async fn shutdown(mut self) -> Result<(), BrainError> {
        self.stop.cancel();
        let result = match tokio::time::timeout(Duration::from_secs(3), &mut self.http).await {
            Ok(Ok(result)) => result.map_err(http_error),
            Ok(Err(_)) => Err(BrainError::ConnectionFailed("MCP 服务异常退出".into())),
            Err(_) => {
                self.http.abort();
                Err(BrainError::ConnectionFailed("MCP 服务关闭超时".into()))
            }
        };
        (&mut self.events)
            .await
            .map_err(|_| BrainError::NotifyFailed("会话事件订阅异常退出".into()))?;
        result
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[derive(Clone)]
struct RequestPolicy {
    bearer_token: Option<Arc<str>>,
    on_request: Option<Arc<dyn Fn() + Send + Sync>>,
}

async fn authorize_and_observe(
    State(policy): State<RequestPolicy>,
    mut request: Request,
    next: Next,
) -> Response {
    let authorization = request.headers_mut().remove(header::AUTHORIZATION);
    if let Some(expected) = &policy.bearer_token {
        let valid = authorization
            .as_ref()
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split_once(' '))
            .is_some_and(|(scheme, token)| {
                scheme.eq_ignore_ascii_case("Bearer")
                    && bool::from(token.as_bytes().ct_eq(expected.as_bytes()))
            });
        if !valid {
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Bearer")],
            )
                .into_response();
        }
    }
    let observe = matches!(*request.method(), Method::GET | Method::POST);
    let response = next.run(request).await;
    if observe && response.status().is_success() {
        if let Some(callback) = policy.on_request {
            callback();
        }
    }
    response
}

fn http_error(error: io::Error) -> BrainError {
    BrainError::ConnectionFailed(format!("本地 MCP 服务: {error}"))
}

#[derive(Clone)]
struct RequestUpdate {
    session_id: String,
    request_id: String,
    status: SessionStatus,
    error: Option<String>,
}

impl RequestUpdate {
    fn from_event(event: &SessionEvent) -> Option<Self> {
        let (status, error) = match &event.kind {
            SessionEventKind::Completed { .. } => (SessionStatus::Completed, None),
            SessionEventKind::Failed { message } => (SessionStatus::Failed, Some(message.clone())),
            SessionEventKind::Cancelled => (SessionStatus::Cancelled, None),
            _ => return None,
        };
        Some(Self {
            session_id: event.session_id.clone(),
            request_id: event.request_id.clone()?,
            status,
            error,
        })
    }
}

struct McpState {
    runtime: Arc<TetherRuntime>,
    brain_id: String,
    notifications: McpNotifications,
    recent: Mutex<VecDeque<RequestUpdate>>,
}

impl McpState {
    fn forward_events(
        &self,
        receiver: mpsc::Receiver<RuntimeEvent>,
        stop: &CancellationToken,
        on_event: Option<&EventCallback>,
    ) {
        while !stop.is_cancelled() {
            let change = match receiver.recv_timeout(Duration::from_millis(100)) {
                Ok(change) => change,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            let (update, event) = match change {
                RuntimeEvent::SessionEventAppended(event) => {
                    let Some(update) = RequestUpdate::from_event(&event) else {
                        continue;
                    };
                    (update, Some(event))
                }
                RuntimeEvent::RequestPersistenceFailed {
                    session_id,
                    request_id,
                    message,
                } => (
                    RequestUpdate {
                        session_id,
                        request_id,
                        status: SessionStatus::Failed,
                        error: Some(message),
                    },
                    None,
                ),
                _ => continue,
            };
            let Ok((session, events)) = self.runtime.session_timeline(&update.session_id) else {
                continue;
            };
            if !matches!(session.origin, SessionOrigin::Brain { brain_id } if brain_id == self.brain_id)
                && !events.iter().any(|event| {
                    event.request_id.as_deref() == Some(update.request_id.as_str())
                        && matches!(&event.kind, SessionEventKind::Prompt { sender, .. } if sender == &self.brain_id)
                })
            {
                continue;
            }
            {
                let mut recent = self.recent.lock().unwrap();
                if recent.len() == RECENT_REQUESTS {
                    recent.pop_front();
                }
                recent.push_back(update.clone());
            }
            if let (Some(event), Some(callback)) = (event, on_event) {
                if callback(&event).is_ok() {
                    continue;
                }
            }
            let _ = self.notifications.0.send(update);
        }
    }
}

struct TetherMcp {
    state: Arc<McpState>,
    tool_router: ToolRouter<Self>,
    notification_task: OnceLock<AbortHandle>,
    notify_info: Arc<AtomicBool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ListSessions {
    workspace_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct StartSession {
    workspace_id: String,
    runner_id: Option<String>,
    prompt: String,
    title: Option<String>,
    model: Option<String>,
    thinking_level: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SendMessage {
    session_id: String,
    prompt: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct GetRequestResult {
    session_id: String,
    request_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct GetSessionHistory {
    session_id: String,
    limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct CancelRequest {
    request_id: Option<String>,
    session_id: Option<String>,
}

#[derive(Serialize)]
struct Turn {
    request_id: Option<String>,
    sender: Option<String>,
    prompt: Option<String>,
    images: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    steers: Vec<Value>,
    status: SessionStatus,
    thinking_summary: String,
    assistant_output: String,
    tool_calls: Vec<Value>,
    summary: Option<String>,
    changed_files: Vec<String>,
    error: Option<String>,
}

impl Turn {
    fn new(request_id: Option<String>, status: SessionStatus) -> Self {
        Self {
            request_id,
            sender: None,
            prompt: None,
            images: Vec::new(),
            steers: Vec::new(),
            status,
            thinking_summary: String::new(),
            assistant_output: String::new(),
            tool_calls: Vec::new(),
            summary: None,
            changed_files: Vec::new(),
            error: None,
        }
    }

    fn apply(&mut self, kind: SessionEventKind) {
        match kind {
            SessionEventKind::Prompt {
                sender,
                text,
                images,
            } => {
                let images: Vec<_> = images
                    .into_iter()
                    .map(|image| {
                        let name = image.name.or_else(|| {
                            image
                                .path
                                .file_name()
                                .map(|name| name.to_string_lossy().into_owned())
                        });
                        json!({ "name": name, "mime_type": image.mime_type })
                    })
                    .collect();
                if self.prompt.is_none() {
                    self.sender = Some(sender);
                    self.prompt = Some(text);
                    self.images = images;
                } else {
                    self.steers
                        .push(json!({ "sender": sender, "prompt": text, "images": images }));
                }
            }
            SessionEventKind::ThoughtDelta { text } => self.thinking_summary.push_str(&text),
            SessionEventKind::AssistantDelta { text } => self.assistant_output.push_str(&text),
            SessionEventKind::ToolCall {
                tool_name,
                summary,
                ok,
            } => {
                self.tool_calls
                    .push(json!({ "tool_name": tool_name, "summary": summary, "ok": ok }));
            }
            SessionEventKind::Completed {
                summary,
                changed_files,
            } => {
                self.status = SessionStatus::Completed;
                self.summary = Some(summary);
                self.changed_files = changed_files;
            }
            SessionEventKind::Failed { message } => {
                self.status = SessionStatus::Failed;
                self.error = Some(message);
            }
            SessionEventKind::Cancelled => self.status = SessionStatus::Cancelled,
        }
    }
}

fn session_metadata(session: &Session) -> Value {
    json!({
        "id": session.id,
        "title": session.title,
        "workspace_id": session.workspace_id,
        "runner_id": session.runner_id,
        "origin": session.origin,
        "status": session.status,
        "updated_at_ms": session.updated_at_ms,
    })
}

fn session_list(sessions: Vec<Session>, workspace_id: Option<&str>) -> Value {
    let workspace_id = workspace_id.filter(|id| !id.trim().is_empty());
    let sessions: Vec<_> = sessions
        .iter()
        .filter(|session| workspace_id.is_none_or(|id| session.workspace_id == id))
        .map(session_metadata)
        .collect();
    json!({ "sessions": sessions })
}

fn session_history(session: &Session, events: Vec<SessionEvent>, limit: Option<usize>) -> Value {
    let limit = limit.unwrap_or(10).clamp(1, 50);
    let mut turns: Vec<Turn> = Vec::new();
    for event in events {
        if (event.request_id.is_none() && matches!(event.kind, SessionEventKind::Prompt { .. }))
            || turns.last().is_none_or(|turn| {
                event.request_id.is_some() && event.request_id != turn.request_id
            })
        {
            turns.push(Turn::new(event.request_id, SessionStatus::Running));
        }
        turns.last_mut().unwrap().apply(event.kind);
    }
    let total_turns = turns.len();
    let start = total_turns.saturating_sub(limit);
    let turns = &mut turns[start..];
    if let Some((latest, previous)) = turns.split_last_mut() {
        // 运行时重启后只更新会话状态，已经中断的请求可能缺少终态事件。
        if latest.status == SessionStatus::Running {
            latest.status = session.status;
        }
        for turn in previous
            .iter_mut()
            .filter(|turn| turn.status == SessionStatus::Running)
        {
            turn.status = SessionStatus::Cancelled;
        }
    }
    json!({
        "session": session_metadata(session),
        "total_turns": total_turns,
        "returned_turns": turns.len(),
        "has_more": start > 0,
        "turns": turns,
    })
}

#[tool_router]
impl TetherMcp {
    #[tool(description = "列出已授权的工作区、权限模式和默认执行器")]
    async fn list_workspaces(&self) -> ToolResult {
        self.with_runtime(|state| {
            let workspaces = state.runtime.list_workspaces().map_err(runtime_error)?;
            Ok(CallToolResult::structured(
                json!({ "workspaces": workspaces }),
            ))
        })
        .await
    }

    #[tool(description = "探测本机执行器及其可用模型")]
    async fn list_runners(&self) -> ToolResult {
        self.with_runtime(|state| {
            Ok(CallToolResult::structured(
                json!({ "runners": state.runtime.detect_runners() }),
            ))
        })
        .await
    }

    #[tool(description = "列出 Tether 会话及其来源、状态和更新时间，可按 workspace_id 过滤")]
    async fn list_sessions(&self, Parameters(args): Parameters<ListSessions>) -> ToolResult {
        self.with_runtime(move |state| {
            let sessions = state.runtime.list_sessions().map_err(runtime_error)?;
            Ok(CallToolResult::structured(session_list(
                sessions,
                args.workspace_id.as_deref(),
            )))
        })
        .await
    }

    #[tool(description = "在授权工作区启动新会话，立即返回供轮询的会话和请求 ID")]
    async fn start_session(&self, Parameters(args): Parameters<StartSession>) -> ToolResult {
        self.with_runtime(move |state| {
            if args.prompt.trim().is_empty() {
                return Err(runtime_error(RuntimeError::EmptyPrompt));
            }
            let runtime = &state.runtime;
            let workspace = runtime
                .list_workspaces()
                .map_err(runtime_error)?
                .into_iter()
                .find(|workspace| workspace.id == args.workspace_id)
                .ok_or_else(|| runtime_error(RuntimeError::WorkspaceNotFound(args.workspace_id)))?;
            let detected = runtime.detect_runners();
            let available = |id: &str| {
                detected
                    .iter()
                    .find(|runner| runner.id == id && runner.available)
            };
            let runner = match args.runner_id.as_deref() {
                Some(id) => available(id),
                None => workspace
                    .default_runner
                    .as_deref()
                    .and_then(available)
                    .or_else(|| detected.iter().find(|runner| runner.available)),
            }
            .ok_or_else(|| ErrorData::invalid_params("没有可用的指定执行器或默认执行器", None))?;
            let title = args
                .title
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| {
                    args.prompt
                        .trim()
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .chars()
                        .take(80)
                        .collect()
                });
            let model = args.model.filter(|value| !value.trim().is_empty());
            let thinking_level = args
                .thinking_level
                .filter(|value| !value.trim().is_empty())
                .or_else(|| match model.as_deref() {
                    Some(model)
                        if runner.detected_models.iter().any(|id| id == model)
                            || runner.default_model.as_deref() == Some(model) =>
                    {
                        runner
                            .default_thinking_level_for(Some(model))
                            .map(str::to_owned)
                    }
                    Some(_) => None,
                    None => runner.default_thinking_level.clone(),
                });
            let session = runtime
                .create_session(
                    &workspace.id,
                    &runner.id,
                    SessionOrigin::Brain {
                        brain_id: state.brain_id.clone(),
                    },
                    title,
                    model.or_else(|| runner.default_model.clone()),
                    thinking_level,
                )
                .map_err(runtime_error)?;
            let request_id = runtime
                .send_prompt(&session.id, &state.brain_id, args.prompt)
                .map_err(runtime_error)?;
            Ok(accepted(session.id, request_id))
        })
        .await
    }

    #[tool(description = "在已有会话中发送新指令，立即返回供轮询的请求 ID")]
    async fn send_message(&self, Parameters(args): Parameters<SendMessage>) -> ToolResult {
        self.with_runtime(move |state| {
            let request_id = state
                .runtime
                .send_prompt(&args.session_id, &state.brain_id, args.prompt)
                .map_err(runtime_error)?;
            Ok(accepted(args.session_id, request_id))
        })
        .await
    }

    #[tool(description = "查询指定请求，或查询会话最后一轮的进度和结果")]
    async fn get_request_result(
        &self,
        Parameters(args): Parameters<GetRequestResult>,
    ) -> ToolResult {
        self.with_runtime(move |state| {
            let (session, events) = state
                .runtime
                .session_timeline(&args.session_id)
                .map_err(runtime_error)?;
            let latest_id = events
                .iter()
                .rev()
                .find_map(|event| event.request_id.clone());
            let request_id = args.request_id.or_else(|| latest_id.clone());
            let status = if request_id == latest_id {
                session.status
            } else {
                SessionStatus::Cancelled
            };
            let mut turn = Turn::new(request_id, status);
            if let Some(request_id) = turn.request_id.clone() {
                let mut matches = events
                    .into_iter()
                    .filter(|event| event.request_id.as_deref() == Some(request_id.as_str()))
                    .peekable();
                if matches.peek().is_none() {
                    return Err(ErrorData::invalid_params("请求不属于该会话", None));
                }
                for event in matches {
                    turn.apply(event.kind);
                }
                if let Some(update) = state.recent.lock().unwrap().iter().rev().find(|update| {
                    update.session_id == session.id && update.request_id == request_id
                }) {
                    turn.status = update.status;
                    turn.error.clone_from(&update.error);
                }
            }
            Ok(CallToolResult::structured(json!({
                "session_id": session.id,
                "request_id": turn.request_id,
                "status": turn.status,
                "sender": turn.sender,
                "prompt": turn.prompt,
                "image_count": turn.images.len(),
                "thinking_summary": turn.thinking_summary,
                "tool_calls": turn.tool_calls,
                "assistant_output": turn.assistant_output,
                "summary": turn.summary,
                "changed_files": turn.changed_files,
                "error": turn.error,
            })))
        })
        .await
    }

    #[tool(
        description = "按轮次读取 Tether 会话历史，返回最近的轮次并按时间升序排列（limit 默认 10，范围 1 至 50）"
    )]
    async fn get_session_history(
        &self,
        Parameters(args): Parameters<GetSessionHistory>,
    ) -> ToolResult {
        self.with_runtime(move |state| {
            let (session, events) = state
                .runtime
                .session_timeline(&args.session_id)
                .map_err(runtime_error)?;
            Ok(CallToolResult::structured(session_history(
                &session, events, args.limit,
            )))
        })
        .await
    }

    #[tool(description = "按请求 ID 或会话 ID 取消正在运行的任务")]
    async fn cancel_request(&self, Parameters(args): Parameters<CancelRequest>) -> ToolResult {
        self.with_runtime(move |state| {
            let cancelled = match (args.request_id, args.session_id) {
                (Some(request_id), None) => state.runtime.cancel_request(&request_id),
                (None, Some(session_id)) => state.runtime.cancel_session(&session_id),
                _ => {
                    return Err(ErrorData::invalid_params(
                        "请提供 request_id 或 session_id 其中之一",
                        None,
                    ))
                }
            };
            Ok(CallToolResult::structured(
                json!({ "cancelled": cancelled }),
            ))
        })
        .await
    }
}

impl TetherMcp {
    async fn with_runtime(
        &self,
        call: impl FnOnce(&McpState) -> ToolResult + Send + 'static,
    ) -> ToolResult {
        let state = self.state.clone();
        tokio::task::spawn_blocking(move || call(&state))
            .await
            .map_err(|_| ErrorData::internal_error("运行时请求异常退出", None))?
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for TetherMcp {
    #[allow(deprecated)]
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_logging()
                .build(),
        )
        .with_server_info(Implementation::new("tether", env!("CARGO_PKG_VERSION")))
    }

    #[allow(deprecated)]
    async fn set_level(
        &self,
        request: rmcp::model::SetLevelRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        use rmcp::model::LoggingLevel;

        self.notify_info.store(
            matches!(request.level, LoggingLevel::Debug | LoggingLevel::Info),
            Ordering::Relaxed,
        );
        Ok(())
    }

    #[allow(deprecated)]
    async fn on_initialized(&self, context: NotificationContext<RoleServer>) {
        use rmcp::model::{LoggingLevel, LoggingMessageNotificationParam};

        self.notification_task.get_or_init(|| {
            let mut notifications = self.state.notifications.0.subscribe();
            let notify_info = self.notify_info.clone();
            tokio::spawn(async move {
                loop {
                    let update = match notifications.recv().await {
                        Ok(update) => update,
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    };
                    if !notify_info.load(Ordering::Relaxed) {
                        continue;
                    }
                    let data = json!({
                        "session_id": update.session_id,
                        "request_id": update.request_id,
                        "status": update.status,
                    });
                    let notification =
                        LoggingMessageNotificationParam::new(LoggingLevel::Info, data)
                            .with_logger("tether.request");
                    if context
                        .peer
                        .notify_logging_message(notification)
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .abort_handle()
        });
    }
}

impl Drop for TetherMcp {
    fn drop(&mut self) {
        if let Some(task) = self.notification_task.get() {
            task.abort();
        }
    }
}

fn accepted(session_id: String, request_id: String) -> CallToolResult {
    CallToolResult::structured(json!({
        "session_id": session_id,
        "request_id": request_id,
        "status": SessionStatus::Running,
    }))
}

fn runtime_error(error: RuntimeError) -> ErrorData {
    let message = error.to_string();
    match error {
        RuntimeError::Storage(_) | RuntimeError::Worker(_) => {
            ErrorData::internal_error(message, None)
        }
        _ => ErrorData::invalid_params(message, None),
    }
}
