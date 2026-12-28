use crate::mcp_events::{Events, SubscriptionStore};
pub use crate::mcp_events::{PrincipalValidator, SubscriptionPrincipal};
use crate::BotError;
use axum::{
    extract::{Request, State},
    http::{header, HeaderValue, Method, StatusCode},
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
        Arc, Mutex, OnceLock, Weak,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tether_core::{
    bot_tools::{BotAuditEvent, BotResource, ResourceContent, ToolContent, ToolReply, ToolTarget},
    RunnerInfo, RuntimeError, RuntimeEvent, Session, SessionChangesPage, SessionEvent,
    SessionEventKind, SessionOrigin, SessionStatus, TetherRuntime,
};
use tokio::{
    net::TcpListener,
    sync::{broadcast, mpsc},
    task::{AbortHandle, JoinError, JoinHandle},
};
use tokio_util::sync::CancellationToken;

#[cfg(test)]
pub(crate) mod tests;

const RECENT_REQUESTS: usize = 128;
const RUNNER_CACHE_TTL: Duration = Duration::from_secs(15);
type ToolResult = Result<CallToolResult, ErrorData>;
type ValidateBearer = Arc<dyn Fn(&str) -> Option<SubscriptionPrincipal> + Send + Sync>;
type EventCallback = Arc<dyn Fn(&SessionEvent) -> Result<(), BotError> + Send + Sync>;

#[derive(Clone)]
pub struct BearerValidator {
    pub validate: ValidateBearer,
    pub challenge: HeaderValue,
}

impl BearerValidator {
    pub fn token_matches(value: &str, expected: &str) -> bool {
        value.as_bytes().ct_eq(expected.as_bytes()).into()
    }
}

pub struct McpServerOptions {
    pub default_principal: Option<SubscriptionPrincipal>,
    pub principal_validator: PrincipalValidator,
    pub(crate) subscriptions: Option<Arc<SubscriptionStore>>,
    pub bot_id: String,
    pub port: u16,
    pub target: ToolTarget,
    pub bearer_token: Option<String>,
    pub bearer_validator: Option<BearerValidator>,
    /// 额外受信任的反代入口，限定 Host 和 Origin。
    pub allowed_origins: Vec<String>,
    /// 与 /mcp 共用监听器，自行处理鉴权。
    pub extra_routes: Option<Router>,
    /// GET 或 POST 通过校验并获得成功响应时触发。
    pub on_request: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 适配器可接管终态推送，并使用 notifications 向活跃的 MCP 会话投递。
    pub on_event: Option<EventCallback>,
    pub notifications: McpNotifications,
}

impl McpServerOptions {
    pub(crate) fn bind_events(&mut self, config: &crate::BotConfig, principal_id: String) {
        let principal = SubscriptionPrincipal {
            bot_id: self.bot_id.clone(),
            principal_id,
        };
        self.default_principal = Some(principal.clone());
        self.subscriptions = Some(config.subscriptions.clone());
        let binding = config.binding.clone();
        self.principal_validator = Arc::new(move |p| !binding.is_cancelled() && *p == principal);
    }
    pub fn new(bot_id: impl Into<String>, port: u16) -> Self {
        Self::for_target(bot_id, port, ToolTarget::Bots)
    }

    pub fn for_target(bot_id: impl Into<String>, port: u16, target: ToolTarget) -> Self {
        Self {
            bot_id: bot_id.into(),
            port,
            target,
            default_principal: None,
            principal_validator: Arc::new(|_| false),
            subscriptions: None,
            bearer_token: None,
            bearer_validator: None,
            allowed_origins: Vec::new(),
            extra_routes: None,
            on_request: None,
            on_event: None,
            notifications: McpNotifications::default(),
        }
    }

    pub fn with_target(mut self, target: ToolTarget) -> Self {
        self.target = target;
        self
    }
}

/// 在本地回环随机端口启动面向指定目标（Bot 或执行器）的 MCP 服务。
pub async fn spawn_local_mcp_for_target(
    runtime: Arc<TetherRuntime>,
    caller_id: impl Into<String>,
    target: ToolTarget,
    bearer_token: Option<String>,
) -> Result<McpServer, BotError> {
    let mut options = McpServerOptions::for_target(caller_id, 0, target);
    options.bearer_token = bearer_token;
    McpServer::start(runtime, options).await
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
    events: JoinHandle<Result<(), JoinError>>,
    deliveries: Option<JoinHandle<()>>,
}

impl McpServer {
    pub async fn start(
        runtime: Arc<TetherRuntime>,
        options: McpServerOptions,
    ) -> Result<Self, BotError> {
        let request_identity =
            options.target == ToolTarget::Runners && options.bearer_validator.is_some();
        let validator =
            match (options.bearer_token, options.bearer_validator) {
                (Some(_), Some(_)) => {
                    return Err(BotError::InvalidConfig("只能指定一种 MCP 鉴权方式".into()))
                }
                (Some(token), None) => {
                    if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
                        return Err(BotError::InvalidConfig(
                            "MCP Bearer Token 格式不正确".into(),
                        ));
                    }
                    let principal = options.default_principal.clone().unwrap_or_else(|| {
                        SubscriptionPrincipal {
                            bot_id: options.bot_id.clone(),
                            principal_id: crate::mcp_events::hash(&token),
                        }
                    });
                    Some(BearerValidator {
                        validate: Arc::new(move |value| {
                            BearerValidator::token_matches(value, &token).then(|| principal.clone())
                        }),
                        challenge: HeaderValue::from_static("Bearer"),
                    })
                }
                (None, validator) => validator,
            };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, options.port))
            .await
            .map_err(http_error)?;
        let address = listener.local_addr().map_err(http_error)?;
        let stop = CancellationToken::new();
        let event_service = match options.subscriptions {
            Some(store)
                if options.target == ToolTarget::Bots
                    && (validator.is_some() || options.default_principal.is_some()) =>
            {
                Some(
                    Events::prepare(
                        options.bot_id.clone(),
                        runtime.bot_tools.clone(),
                        store,
                        options.principal_validator,
                        stop.clone(),
                    )
                    .await?,
                )
            }
            _ => None,
        };
        let state = Arc::new(McpState {
            request_identity,
            event_service: event_service.clone(),
            runtime,
            bot_id: options.bot_id,
            target: options.target,
            notifications: options.notifications,
            recent: Mutex::default(),
            runner_cache_expires_at: Mutex::new(Instant::now() + RUNNER_CACHE_TTL),
        });
        let handlers = state.clone();
        let mut transport = StreamableHttpServerConfig::default()
            .with_cancellation_token(stop.child_token())
            .with_json_response(true)
            .with_allowed_origins([
                format!("http://{address}"),
                format!("http://localhost:{}", address.port()),
            ]);
        for origin in options.allowed_origins {
            let url = url::Url::parse(&origin)
                .ok()
                .filter(|url| {
                    matches!(url.scheme(), "http" | "https")
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.path() == "/"
                        && url.query().is_none()
                        && url.fragment().is_none()
                })
                .ok_or_else(|| BotError::InvalidConfig("MCP 反代 Origin 无效".into()))?;
            transport.allowed_hosts.push(url.authority().into());
            // rmcp 中省略端口会匹配任意端口。
            transport.allowed_origins.push(format!(
                "{}://{}:{}",
                url.scheme(),
                url.host_str().unwrap(),
                url.port_or_known_default().unwrap()
            ));
        }
        let service = StreamableHttpService::new(
            move || Ok(TetherMcp::from_state(handlers.clone())),
            Arc::new(LocalSessionManager::default()),
            transport,
        );
        let router = Router::new().route_service("/mcp", service).route_layer(
            middleware::from_fn_with_state(
                RequestPolicy {
                    validator,
                    default_principal: options.default_principal,
                    event_service,
                    on_request: options.on_request,
                },
                authorize_and_observe,
            ),
        );
        let router = match options.extra_routes {
            Some(routes) => router.merge(routes),
            None => router,
        };
        let receiver = RuntimeEventRelay::subscribe(&state.runtime).map_err(http_error)?;
        let deliveries = state.event_service.clone().map(Events::spawn);
        let events = tokio::spawn(state.forward_events(receiver, stop.clone(), options.on_event));
        let http_stop = stop.clone();
        let http = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(http_stop.cancelled_owned())
                .await
        });
        Ok(Self {
            address,
            deliveries,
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

    pub async fn shutdown(mut self) -> Result<(), BotError> {
        self.stop.cancel();
        if let Some(worker) = self.deliveries.take() {
            let _ = worker.await;
        }
        let result = match tokio::time::timeout(Duration::from_secs(3), &mut self.http).await {
            Ok(Ok(result)) => result.map_err(http_error),
            Ok(Err(_)) => Err(BotError::ConnectionFailed("MCP 服务异常退出".into())),
            Err(_) => {
                self.http.abort();
                Err(BotError::ConnectionFailed("MCP 服务关闭超时".into()))
            }
        };
        (&mut self.events)
            .await
            .and_then(|result| result)
            .map_err(|_| BotError::NotifyFailed("会话事件订阅异常退出".into()))?;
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
    default_principal: Option<SubscriptionPrincipal>,
    event_service: Option<Arc<Events>>,
    validator: Option<BearerValidator>,
    on_request: Option<Arc<dyn Fn() + Send + Sync>>,
}

async fn authorize_and_observe(
    State(policy): State<RequestPolicy>,
    mut request: Request,
    next: Next,
) -> Response {
    let authorization = request.headers_mut().remove(header::AUTHORIZATION);
    let principal = if let Some(validator) = policy.validator {
        let valid = authorization
            .as_ref()
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
            .and_then(|(_, token)| (validator.validate)(token));
        if valid.is_none() {
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, validator.challenge)],
            )
                .into_response();
        }
        valid
    } else {
        policy.default_principal
    };
    let enabled = principal
        .as_ref()
        .is_some_and(|p| policy.event_service.as_ref().is_some_and(|e| e.allowed(p)));
    if let Some(principal) = principal {
        request.extensions_mut().insert(principal);
    }
    let discover = if enabled && request.method() == Method::POST {
        let Ok(bytes) =
            axum::body::to_bytes(std::mem::take(request.body_mut()), 4 * 1024 * 1024).await
        else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        #[derive(Deserialize)]
        struct MethodName {
            method: String,
        }
        let discover = serde_json::from_slice::<MethodName>(&bytes)
            .is_ok_and(|v| matches!(v.method.as_str(), "initialize" | "server/discover"));
        *request.body_mut() = bytes.into();
        discover
    } else {
        false
    };
    let observe = matches!(*request.method(), Method::GET | Method::POST);
    let mut response = next.run(request).await;
    if discover && response.status() == StatusCode::OK {
        // rmcp 的旧版 initialize 使用有限的 SSE 响应，保留其预热帧及分隔符。
        let Ok(bytes) =
            axum::body::to_bytes(std::mem::take(response.body_mut()), 4 * 1024 * 1024).await
        else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let inject = |data: &[u8]| -> Option<String> {
            let mut value: Value = serde_json::from_slice(data).ok()?;
            let caps = value.pointer_mut("/result/capabilities")?.as_object_mut()?;
            caps.insert("events".into(), json!({}));
            Some(value.to_string())
        };
        let updated = inject(&bytes).or_else(|| {
            let body = std::str::from_utf8(&bytes).ok()?;
            body.lines().find_map(|line| {
                let updated = inject(line.strip_prefix("data:")?.as_bytes())?;
                Some(body.replacen(line, &format!("data: {updated}"), 1))
            })
        });
        if let Some(updated) = updated {
            response.headers_mut().remove(header::CONTENT_LENGTH);
            *response.body_mut() = updated.into();
        } else {
            *response.body_mut() = bytes.into();
        }
    }
    if observe && response.status().is_success() {
        if let Some(callback) = policy.on_request {
            callback();
        }
    }
    response
}

fn http_error(error: io::Error) -> BotError {
    BotError::ConnectionFailed(format!("本地 MCP 服务: {error}"))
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

    fn belongs_to(
        &self,
        session: &Session,
        bot_id: &str,
        timeline: impl FnOnce() -> Result<(Session, Vec<SessionEvent>), RuntimeError>,
    ) -> bool {
        matches!(&session.origin, SessionOrigin::Bot { bot_id: origin } if origin == bot_id)
            || (session.has_bot_prompt
                && timeline().is_ok_and(|(_, events)| {
                    events.iter().any(|event| {
                        event.request_id.as_deref() == Some(self.request_id.as_str())
                            && matches!(&event.kind, SessionEventKind::Prompt { sender, .. } if sender == bot_id)
                    })
                }))
    }
}

#[derive(Clone)]
struct RequestCompletion {
    update: RequestUpdate,
    event: Option<SessionEvent>,
}

// 内核的同步订阅随运行时关闭。每个运行时共用一个阻塞接收线程，
// 各 MCP 服务用可独立取消的异步订阅接收终态。
struct RuntimeEventRelay {
    runtime: Weak<TetherRuntime>,
    subscribers: Mutex<Vec<mpsc::UnboundedSender<RequestCompletion>>>,
}

impl RuntimeEventRelay {
    fn subscribe(
        runtime: &Arc<TetherRuntime>,
    ) -> io::Result<mpsc::UnboundedReceiver<RequestCompletion>> {
        static RELAYS: Mutex<Vec<Weak<RuntimeEventRelay>>> = Mutex::new(Vec::new());

        let (sender, receiver) = mpsc::unbounded_channel();
        let mut relays = RELAYS.lock().unwrap();
        relays.retain(|relay| relay.strong_count() > 0);
        let runtime_ref = Arc::downgrade(runtime);
        if let Some(relay) = relays
            .iter()
            .filter_map(Weak::upgrade)
            .find(|relay| relay.runtime.ptr_eq(&runtime_ref))
        {
            let mut subscribers = relay.subscribers.lock().unwrap();
            subscribers.retain(|subscriber| !subscriber.is_closed());
            subscribers.push(sender);
            return Ok(receiver);
        }

        let relay = Arc::new(Self {
            runtime: runtime_ref,
            subscribers: Mutex::new(vec![sender]),
        });
        let relay_ref = Arc::downgrade(&relay);
        let events = runtime.subscribe();
        thread::Builder::new()
            .name("tether-mcp-events".into())
            .spawn(move || {
                for change in events {
                    let completion = match change {
                        RuntimeEvent::SessionEventAppended(event) => {
                            let Some(update) = RequestUpdate::from_event(&event) else {
                                continue;
                            };
                            RequestCompletion {
                                update,
                                event: Some(event),
                            }
                        }
                        RuntimeEvent::RequestPersistenceFailed {
                            session_id,
                            request_id,
                            message,
                        } => RequestCompletion {
                            update: RequestUpdate {
                                session_id,
                                request_id,
                                status: SessionStatus::Failed,
                                error: Some(message),
                            },
                            event: None,
                        },
                        _ => continue,
                    };
                    relay
                        .subscribers
                        .lock()
                        .unwrap()
                        .retain(|subscriber| subscriber.send(completion.clone()).is_ok());
                }
            })?;
        relays.push(relay_ref);
        Ok(receiver)
    }
}

struct McpState {
    request_identity: bool,
    event_service: Option<Arc<Events>>,
    runtime: Arc<TetherRuntime>,
    bot_id: String,
    target: ToolTarget,
    notifications: McpNotifications,
    recent: Mutex<VecDeque<RequestUpdate>>,
    // 内核缓存不带时间戳，服务启动时给已有探测结果一个复用窗口。
    runner_cache_expires_at: Mutex<Instant>,
}

impl McpState {
    fn detect_runners(&self) -> Vec<RunnerInfo> {
        let runners = self.runtime.detect_runners();
        *self.runner_cache_expires_at.lock().unwrap() = Instant::now() + RUNNER_CACHE_TTL;
        runners
    }

    async fn forward_events(
        self: Arc<Self>,
        mut receiver: mpsc::UnboundedReceiver<RequestCompletion>,
        stop: CancellationToken,
        on_event: Option<EventCallback>,
    ) -> Result<(), JoinError> {
        loop {
            let RequestCompletion { update, event } = tokio::select! {
                biased;
                _ = stop.cancelled() => return Ok(()),
                completion = receiver.recv() => match completion {
                    Some(completion) => completion,
                    None => return Ok(()),
                },
            };
            let state = self.clone();
            let on_event = on_event.clone();
            tokio::task::spawn_blocking(move || {
                let Ok(Some(session)) = state.runtime.get_session(&update.session_id) else {
                    return;
                };
                if !update.belongs_to(&session, &state.bot_id, || {
                    state.runtime.session_timeline(&update.session_id)
                }) {
                    return;
                }
                {
                    let mut recent = state.recent.lock().unwrap();
                    if recent.len() == RECENT_REQUESTS {
                        recent.pop_front();
                    }
                    recent.push_back(update.clone());
                }
                if let (Some(event), Some(callback)) = (event, on_event) {
                    if callback(&event).is_ok() {
                        return;
                    }
                }
                let _ = state.notifications.0.send(update);
            })
            .await?;
        }
    }
}

pub struct TetherMcp {
    state: Arc<McpState>,
    tool_router: ToolRouter<Self>,
    notification_task: OnceLock<AbortHandle>,
    notify_info: Arc<AtomicBool>,
}

impl TetherMcp {
    pub fn new(runtime: Arc<TetherRuntime>, bot_id: impl Into<String>) -> Self {
        Self::new_for_target(runtime, bot_id, ToolTarget::Bots)
    }

    pub fn new_for_target(
        runtime: Arc<TetherRuntime>,
        caller_id: impl Into<String>,
        target: ToolTarget,
    ) -> Self {
        Self::from_state(Arc::new(McpState {
            request_identity: false,
            event_service: None,
            runtime,
            bot_id: caller_id.into(),
            target,
            notifications: McpNotifications::default(),
            recent: Mutex::default(),
            runner_cache_expires_at: Mutex::new(Instant::now() + RUNNER_CACHE_TTL),
        }))
    }

    fn from_state(state: Arc<McpState>) -> Self {
        Self {
            state,
            tool_router: Self::tool_router(),
            notification_task: OnceLock::new(),
            notify_info: Arc::new(AtomicBool::new(true)),
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ListSessions {
    /// 默认 main，指定 owner_plugin 时默认 plugin
    #[schemars(with = "Option<DiscoveryScope>")]
    scope: Option<tether_core::SessionScope>,
    owner_plugin: Option<String>,
    workspace_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ListSessionChanges {
    #[schemars(with = "Option<DiscoveryScope>")]
    scope: Option<tether_core::SessionScope>,
    owner_plugin: Option<String>,
    /// 上次同步返回的游标序号；首次同步可省略或传 0
    #[serde(default)]
    cursor: Option<u64>,
    /// 本页最多返回的变更条数（1-100，默认 50）
    #[serde(default)]
    limit: Option<usize>,
    /// 可选：仅返回指定工作区内的会话变更
    #[serde(default)]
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
    /// 可选服务档位 ID，省略时沿用执行器为该模型探测到的默认值。
    service_tier: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SendMessage {
    session_id: String,
    prompt: String,
    /// 仅覆盖本轮服务档位。
    service_tier: Option<String>,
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
    #[serde(skip)]
    tool_indices: std::collections::HashMap<String, usize>,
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
            tool_indices: Default::default(),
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
            SessionEventKind::Plan { .. } => {}
            SessionEventKind::ToolCall {
                tool_name,
                summary,
                ok,
                status,
                call_id,
                ..
            } => {
                // 远程 Bot 仅接收摘要，绝不直接序列化本地工具详情。
                let ok = status.map_or(ok, tether_core::ToolCallStatus::ok);
                let item = json!({"tool_name":tool_name,"summary":summary,"ok":ok});
                if let Some(id) = call_id.filter(|s| !s.is_empty()) {
                    let index = *self.tool_indices.entry(id).or_insert(self.tool_calls.len());
                    if let Some(old) = self.tool_calls.get_mut(index) {
                        if old["ok"].is_null() || ok.is_some() {
                            *old = item;
                        }
                        return;
                    }
                }
                self.tool_calls.push(item);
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

#[derive(schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
enum DiscoveryScope {
    Main,
    Plugin,
    All,
}

fn discovery_scope(
    scope: Option<tether_core::SessionScope>,
    owner: Option<&str>,
) -> tether_core::SessionScope {
    scope.unwrap_or(if owner.is_some() {
        tether_core::SessionScope::Plugin
    } else {
        tether_core::SessionScope::Main
    })
}

fn session_metadata(session: &Session) -> Value {
    json!({
        "id": session.id,
        "title": session.title,
        "workspace_id": session.workspace_id,
        "runner_id": session.runner_id,
        "origin": session.origin,
        "owner_plugin": session.owner_plugin,
        "unread": session.unread,
        "status": session.status,
        "updated_at_ms": session.updated_at_ms,
    })
}

fn session_changes_page(page: SessionChangesPage) -> Value {
    let changes: Vec<_> = page
        .changes
        .iter()
        .map(|change| {
            json!({
                "cursor": change.cursor,
                "kind": change.kind,
                "session_id": change.session_id,
                "workspace_id": change.workspace_id,
                "changed_at_ms": change.changed_at_ms,
                "latest_request_id": change.latest_request_id,
                "session": change.session.as_ref().map(session_metadata),
            })
        })
        .collect();
    json!({
        "cursor": page.cursor,
        "next_cursor": page.next_cursor,
        "latest_cursor": page.latest_cursor,
        "has_more": page.has_more,
        "changes": changes,
    })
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
    #[tool(
        description = "列出已授权的工作区、权限模式和默认执行器",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn list_workspaces(&self) -> ToolResult {
        self.with_runtime(|state| {
            let workspaces = state.runtime.list_workspaces().map_err(runtime_error)?;
            Ok(CallToolResult::structured(
                json!({ "workspaces": workspaces }),
            ))
        })
        .await
    }

    #[tool(
        description = "探测本机执行器及其可用模型",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn list_runners(&self) -> ToolResult {
        self.with_runtime(|state| {
            Ok(CallToolResult::structured(
                json!({ "runners": state.detect_runners() }),
            ))
        })
        .await
    }

    #[tool(
        description = "列出 Tether 会话，默认仅主会话。可传 workspace_id、scope(main/plugin/all)、owner_plugin。已知 session_id 仍可 get_session_history、send_message、cancel_request",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn list_sessions(&self, Parameters(args): Parameters<ListSessions>) -> ToolResult {
        self.with_runtime(move |state| {
            let owner = args.owner_plugin.as_deref();
            let sessions = state
                .runtime
                .list_sessions_scoped(
                    args.workspace_id
                        .as_deref()
                        .filter(|id| !id.trim().is_empty()),
                    discovery_scope(args.scope, owner),
                    owner,
                )
                .map_err(runtime_error)?;
            Ok(CallToolResult::structured(
                json!({"sessions":sessions.iter().map(session_metadata).collect::<Vec<_>>()}),
            ))
        })
        .await
    }

    #[tool(
        description = "按持久化递增游标分页返回上次同步以来新增、更新或删除的 Tether 会话及 next_cursor，默认仅主会话。按 workspace_id + scope(main/plugin/all) + owner_plugin 独立保存游标",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn list_session_changes(
        &self,
        Parameters(args): Parameters<ListSessionChanges>,
    ) -> ToolResult {
        self.with_runtime(move |state| {
            let page = state
                .runtime
                .list_session_changes_scoped(
                    args.cursor.unwrap_or(0),
                    args.limit.unwrap_or(50),
                    args.workspace_id.as_deref(),
                    discovery_scope(args.scope, args.owner_plugin.as_deref()),
                    args.owner_plugin.as_deref(),
                )
                .map_err(runtime_error)?;
            Ok(CallToolResult::structured(session_changes_page(page)))
        })
        .await
    }

    #[tool(
        description = "在授权工作区启动新会话，立即返回供轮询的会话和请求 ID",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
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
            let select_runner = |runners: Vec<RunnerInfo>| {
                let mut available = runners.into_iter().filter(|runner| runner.available);
                match args.runner_id.as_deref() {
                    Some(id) => available.find(|runner| runner.id == id),
                    None => available.min_by_key(|runner| {
                        workspace.default_runner.as_deref() != Some(runner.id.as_str())
                    }),
                }
            };
            let cache_is_fresh = Instant::now() < *state.runner_cache_expires_at.lock().unwrap();
            let runner = cache_is_fresh
                .then(|| select_runner(runtime.runners()))
                .flatten()
                .or_else(|| select_runner(state.detect_runners()))
                .ok_or_else(|| {
                    ErrorData::invalid_params("没有可用的指定执行器或默认执行器", None)
                })?;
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
            let service_tier = args
                .service_tier
                .filter(|value| !value.trim().is_empty())
                .or_else(|| {
                    runner
                        .default_service_tier_for(model.as_deref())
                        .map(str::to_owned)
                });
            let session = runtime
                .create_session_with_options(
                    &workspace.id,
                    &runner.id,
                    SessionOrigin::Bot {
                        bot_id: state.bot_id.clone(),
                    },
                    title,
                    None,
                    model.or_else(|| runner.default_model.clone()),
                    thinking_level,
                    service_tier,
                    None,
                    None,
                )
                .map_err(runtime_error)?;
            let request_id = runtime
                .send_prompt(&session.id, &state.bot_id, args.prompt)
                .map_err(runtime_error)?;
            Ok(accepted(session.id, request_id))
        })
        .await
    }

    #[tool(
        description = "在已有会话中发送新指令，立即返回供轮询的请求 ID",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn send_message(&self, Parameters(args): Parameters<SendMessage>) -> ToolResult {
        self.with_runtime(move |state| {
            let request_id = state
                .runtime
                .send_prompt_with_options(
                    &args.session_id,
                    &state.bot_id,
                    args.prompt,
                    Vec::new(),
                    None,
                    args.service_tier,
                )
                .map_err(runtime_error)?;
            Ok(accepted(args.session_id, request_id))
        })
        .await
    }

    #[tool(
        description = "查询指定请求，或查询会话最后一轮的进度和结果",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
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
        description = "按轮次读取 Tether 会话历史，返回最近的轮次并按时间升序排列（limit 默认 10，范围 1 至 50）",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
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

    #[tool(
        description = "按请求 ID 或会话 ID 取消正在运行的任务",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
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

    fn caller_id(&self, context: &RequestContext<RoleServer>) -> Result<String, ErrorData> {
        if !self.state.request_identity {
            return Ok(self.state.bot_id.clone());
        }
        context
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|parts| parts.extensions.get::<SubscriptionPrincipal>())
            .filter(|principal| !principal.bot_id.is_empty())
            .map(|principal| principal.bot_id.clone())
            .ok_or_else(|| ErrorData::internal_error("Runner MCP 缺少可信会话身份", None))
    }

    fn record_audit(&self, caller_id: &str, tool_name: String, ok: bool, summary: String) {
        self.state.runtime.bot_tools.record_audit(BotAuditEvent {
            bot_id: caller_id.to_owned(),
            tool_name,
            ok,
            summary,
            timestamp_ms: now_timestamp_ms(),
        });
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for TetherMcp {
    async fn on_custom_request(
        &self,
        request: rmcp::model::CustomRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::CustomResult, ErrorData> {
        let unavailable =
            || ErrorData::new(rmcp::model::ErrorCode::METHOD_NOT_FOUND, "未知方法", None);
        let service = self.state.event_service.as_ref().ok_or_else(unavailable)?;
        let principal = context
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|p| p.extensions.get::<SubscriptionPrincipal>())
            .cloned()
            .ok_or_else(unavailable)?;
        service
            .request(
                principal,
                &request.method,
                request.params.unwrap_or(Value::Null),
            )
            .await
            .map(rmcp::model::CustomResult)
    }
    fn accepted_subscription_filter(
        &self,
        _: &rmcp::model::SubscriptionFilter,
    ) -> Option<rmcp::model::SubscriptionFilter> {
        Some(
            rmcp::model::SubscriptionFilter::builder()
                .tools_list_changed()
                .resources_list_changed()
                .build(),
        )
    }

    async fn listen(&self, context: rmcp::service::SubscriptionContext) -> Result<(), ErrorData> {
        let mut changes = self.state.runtime.bot_tools.subscribe();
        let wants_tools = context.accepted().tools_list_changed == Some(true);
        let wants_resources = context.accepted().resources_list_changed == Some(true);
        let wants_changes = wants_tools || wants_resources;
        loop {
            tokio::select! {
                _ = context.cancelled() => return Ok(()),
                result = changes.changed(), if wants_changes => {
                    if result.is_err() {
                        return Ok(());
                    }
                    if wants_tools && context.sink().notify_tool_list_changed().await.is_err() {
                        return Ok(());
                    }
                    if wants_resources
                        && context.sink().notify_resource_list_changed().await.is_err()
                    {
                        return Ok(());
                    }
                }
            }
        }
    }

    fn get_tool(&self, name: &str) -> Option<rmcp::model::Tool> {
        let builtin = if self.state.target == ToolTarget::Bots {
            self.tool_router.get(name).cloned()
        } else {
            None
        };
        builtin.or_else(|| {
            self.state
                .runtime
                .bot_tools
                .get_for(self.state.target, name)
                .map(plugin_tool)
        })
    }

    async fn list_tools(
        &self,
        _: Option<rmcp::model::PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListToolsResult, ErrorData> {
        use rmcp::model::{CacheScope, ListToolsResult, ProtocolVersion, ResultType};
        let mut tools = if self.state.target == ToolTarget::Bots {
            self.tool_router.list_all()
        } else {
            Vec::new()
        };
        tools.extend(
            self.state
                .runtime
                .bot_tools
                .list_for(self.state.target)
                .into_iter()
                .map(plugin_tool),
        );
        let cache = context
            .protocol_version()
            .is_some_and(|version| version >= ProtocolVersion::V_2026_07_28);
        Ok(ListToolsResult {
            tools,
            result_type: Some(ResultType::COMPLETE),
            next_cursor: None,
            meta: None,
            ttl_ms: cache.then_some(0),
            cache_scope: cache.then_some(CacheScope::Public),
        })
    }

    async fn list_resources(
        &self,
        _: Option<rmcp::model::PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListResourcesResult, ErrorData> {
        use rmcp::model::{CacheScope, ListResourcesResult, ProtocolVersion};
        let resources = self
            .state
            .runtime
            .bot_tools
            .list_resources_for(self.state.target)
            .into_iter()
            .map(plugin_resource)
            .collect();
        let mut result = ListResourcesResult::with_all_items(resources);
        if context
            .protocol_version()
            .is_some_and(|version| version >= ProtocolVersion::V_2026_07_28)
        {
            result = result.with_ttl_ms(0).with_cache_scope(CacheScope::Public);
        }
        Ok(result)
    }

    async fn read_resource(
        &self,
        request: rmcp::model::ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ReadResourceResponse, ErrorData> {
        use rmcp::model::ReadResourceResult;
        use tether_core::bot_tools::ToolError;
        let caller_id = self.caller_id(&context)?;
        let Some(resource) = self
            .state
            .runtime
            .bot_tools
            .get_resource_for(self.state.target, &request.uri)
        else {
            return Err(ErrorData::resource_not_found(
                format!("未找到资源: {}", request.uri),
                None,
            ));
        };
        let read = (resource.read)(caller_id.clone(), request.uri.clone());
        let result = tokio::select! {
            biased;
            _ = context.ct.cancelled() => Err(ToolError::Execution("资源读取已取消".into())),
            result = read => result,
        };
        if self.state.request_identity {
            self.record_audit(
                &caller_id,
                "resources/read".into(),
                result.is_ok(),
                if result.is_ok() {
                    "读取成功"
                } else {
                    "读取失败"
                }
                .into(),
            );
        }
        match result {
            Ok(items) => {
                let contents = items.into_iter().map(resource_content_to_mcp).collect();
                Ok(ReadResourceResult::new(contents).into())
            }
            Err(ToolError::InvalidArguments(message)) => {
                Err(ErrorData::invalid_params(message, None))
            }
            Err(ToolError::Execution(message)) => Err(ErrorData::internal_error(message, None)),
        }
    }

    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, ErrorData> {
        use rmcp::{
            handler::server::tool::ToolCallContext,
            model::{CallToolResponse, ContentBlock},
        };
        use tether_core::bot_tools::ToolError;

        let caller_id = self.caller_id(&context)?;
        let tool_name = request.name.to_string();
        if let Some(tool) = self
            .state
            .runtime
            .bot_tools
            .get_for(self.state.target, &tool_name)
        {
            let call = (tool.call)(caller_id.clone(), request.arguments.unwrap_or_default());
            let result = tokio::select! {
                biased;
                _ = context.ct.cancelled() => Err(ToolError::Execution("工具调用已取消".into())),
                result = call => result,
            };
            return match result {
                Ok(reply) => {
                    let summary = summarize_tool_reply(&reply);
                    self.record_audit(&caller_id, tool_name, true, summary);
                    let mut result = CallToolResult::success(
                        reply.content.into_iter().map(tool_content_to_mcp).collect(),
                    );
                    result.structured_content = reply.structured.map(Value::Object);
                    Ok(result.into())
                }
                Err(ToolError::InvalidArguments(message)) => {
                    self.record_audit(&caller_id, tool_name, false, message.clone());
                    Err(ErrorData::invalid_params(message, None))
                }
                Err(ToolError::Execution(message)) => {
                    self.record_audit(&caller_id, tool_name, false, message.clone());
                    Ok(CallToolResult::error(vec![ContentBlock::text(message)]).into())
                }
            };
        }

        if self.state.target != ToolTarget::Bots {
            let message = format!("未找到工具: {tool_name}");
            self.record_audit(&caller_id, tool_name, false, message.clone());
            return Err(ErrorData::invalid_params(message, None));
        }

        let response = self
            .tool_router
            .call(ToolCallContext::new(self, request, context))
            .await;
        match &response {
            Ok(CallToolResponse::Complete(result)) => {
                let ok = result.is_error != Some(true);
                let summary = summarize_call_result(result, ok);
                self.record_audit(&caller_id, tool_name, ok, summary);
            }
            Ok(_) => {
                self.record_audit(&caller_id, tool_name, true, "ok".into());
            }
            Err(error) => {
                self.record_audit(&caller_id, tool_name, false, error.message.to_string());
            }
        }
        response
    }

    #[allow(deprecated)]
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .enable_resources()
                .enable_resources_list_changed()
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
            let mut tools_changed = self.state.runtime.bot_tools.subscribe();
            let notify_info = self.notify_info.clone();
            tokio::spawn(async move {
                loop {
                    let update = match tokio::select! {
                        changed = tools_changed.changed() => {
                            if changed.is_err()
                                || context.peer.notify_tool_list_changed().await.is_err()
                                || context.peer.notify_resource_list_changed().await.is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        update = notifications.recv() => update,
                    } {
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

fn plugin_tool(tool: tether_core::bot_tools::BotTool) -> rmcp::model::Tool {
    let mut result = rmcp::model::Tool::new(tool.name, tool.description, tool.input_schema);
    result.annotations = tool.annotations.map(|hints| {
        rmcp::model::ToolAnnotations::from_raw(
            None,
            hints.read_only_hint,
            hints.destructive_hint,
            hints.idempotent_hint,
            hints.open_world_hint,
        )
    });
    result
}

fn plugin_resource(item: BotResource) -> rmcp::model::Resource {
    let mut resource = rmcp::model::Resource::new(item.uri, item.name);
    if let Some(description) = item.description {
        resource = resource.with_description(description);
    }
    if let Some(mime_type) = item.mime_type {
        resource = resource.with_mime_type(mime_type);
    }
    resource
}

fn tool_content_to_mcp(item: ToolContent) -> rmcp::model::ContentBlock {
    use rmcp::model::{ContentBlock, Resource, ResourceContents};

    match item {
        ToolContent::Text { text } => ContentBlock::text(text),
        ToolContent::Image { data, mime_type } => ContentBlock::image(data, mime_type),
        ToolContent::Resource {
            uri,
            mime_type,
            text,
        } => match text {
            Some(text) => ContentBlock::resource(ResourceContents::TextResourceContents {
                uri,
                mime_type,
                text,
                meta: None,
            }),
            None => {
                let mut resource = Resource::new(uri.clone(), uri);
                if let Some(mime_type) = mime_type {
                    resource = resource.with_mime_type(mime_type);
                }
                ContentBlock::resource_link(resource)
            }
        },
    }
}

fn resource_content_to_mcp(item: ResourceContent) -> rmcp::model::ResourceContents {
    use rmcp::model::ResourceContents;
    match (item.text, item.blob) {
        (Some(text), _) => ResourceContents::TextResourceContents {
            uri: item.uri,
            mime_type: item.mime_type,
            text,
            meta: None,
        },
        (None, Some(blob)) => ResourceContents::BlobResourceContents {
            uri: item.uri,
            mime_type: item.mime_type,
            blob,
            meta: None,
        },
        (None, None) => ResourceContents::TextResourceContents {
            uri: item.uri,
            mime_type: item.mime_type,
            text: String::new(),
            meta: None,
        },
    }
}

fn summarize_tool_reply(reply: &ToolReply) -> String {
    for item in &reply.content {
        match item {
            ToolContent::Text { text } if !text.trim().is_empty() => {
                return truncate_summary(text.trim(), 160);
            }
            ToolContent::Image { mime_type, .. } => {
                return format!("image ({mime_type})");
            }
            ToolContent::Resource { uri, .. } => {
                return format!("resource ({uri})");
            }
            ToolContent::Text { .. } => {}
        }
    }
    "ok".into()
}

fn summarize_call_result(result: &CallToolResult, ok: bool) -> String {
    for block in &result.content {
        if let Some(text) = block.as_text() {
            let trimmed = text.text.trim();
            if !trimmed.is_empty() {
                return truncate_summary(trimmed, 160);
            }
        }
    }
    if ok {
        "ok".into()
    } else {
        "error".into()
    }
}

fn truncate_summary(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn now_timestamp_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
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
        RuntimeError::Storage(tether_core::StoreError::InvalidSessionScope) => {
            ErrorData::invalid_params(message, None)
        }
        RuntimeError::Storage(_) | RuntimeError::Worker(_) => {
            ErrorData::internal_error(message, None)
        }
        _ => ErrorData::invalid_params(message, None),
    }
}
