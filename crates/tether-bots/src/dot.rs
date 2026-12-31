use crate::{
    manager::WEB_URL_FIELD,
    mcp::{McpNotifications, McpServer, McpServerOptions},
    set_status,
    tunnel::{self, TunnelProcess},
    BotAdapter, BotConfig, BotConfigField, BotConfigFieldKind, BotConfigValue, BotConnection,
    BotConnectionState, BotDescriptor, BotError, BotStatus, BotWebNotification, BotWebPresentation,
};
use async_trait::async_trait;
use std::{
    borrow::Cow,
    io,
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::Duration,
};
use tether_core::{SessionEvent, TetherRuntime};
use tokio::{
    sync::{watch, Mutex},
    time::{sleep_until, Instant},
};
use tokio_util::sync::CancellationToken;

#[cfg(all(test, unix))]
mod tests;

const DOT_WEB_URL: &str = "https://chatgpt.com/dots/home";

static DOT: LazyLock<BotDescriptor> = LazyLock::new(|| BotDescriptor {
    id: Cow::Borrowed("dot"),
    display_name: Cow::Borrowed("OpenAI Dot"),
    web_url: Some(Cow::Borrowed(DOT_WEB_URL)),
    web_presentation: Some(BotWebPresentation {
        route_prefix: Some(Cow::Borrowed("/dots/")),
        excluded_routes: Cow::Borrowed(&[
            Cow::Borrowed("/login"),
            Cow::Borrowed("/settings"),
            Cow::Borrowed("/dots/login"),
            Cow::Borrowed("/dots/settings"),
        ]),
        target: Cow::Borrowed("aside.app-shell-left-panel"),
        content: Cow::Borrowed("main[data-app-shell-main-surface]"),
        required: Cow::Borrowed(&[
            Cow::Borrowed("aside.app-shell-left-panel #app-shell-sidebar"),
            Cow::Borrowed("#app-shell-sidebar nav[data-app-navigation-rail='true']"),
        ]),
        flush_overlay: None,
        collapse_variable: Some(Cow::Borrowed("--app-shell-left-panel-width")),
    }),
    web_notification: Some(BotWebNotification {
        busy_selectors: Cow::Borrowed(&[
            Cow::Borrowed("button[data-testid='stop-button']"),
            Cow::Borrowed("button[aria-label*='Stop' i]"),
            Cow::Borrowed("button[aria-label*='停止']"),
        ]),
        latest_message_selectors: Cow::Borrowed(&[
            Cow::Borrowed("[data-message-author-role='assistant']"),
            Cow::Borrowed("article[data-testid^='conversation-turn-']"),
        ]),
        incoming_message_selectors: Cow::Borrowed(&[
            Cow::Borrowed("[data-message-author-role='assistant']"),
            Cow::Borrowed("[data-role='assistant']"),
            Cow::Borrowed("[data-author-role='assistant']"),
        ]),
        outgoing_message_selectors: Cow::Borrowed(&[
            Cow::Borrowed("[data-message-author-role='user']"),
            Cow::Borrowed("[data-role='user']"),
            Cow::Borrowed("[data-author-role='user']"),
        ]),
        message_container_selectors: Cow::Borrowed(&[
            Cow::Borrowed("main.thread-pane"),
            Cow::Borrowed("main [role='log']"),
            Cow::Borrowed("main"),
        ]),
    }),
    fields: Cow::Borrowed(DOT_FIELDS.as_slice()),
});

static DOT_FIELDS: LazyLock<[BotConfigField; 5]> = LazyLock::new(|| {
    [
        BotConfigField {
            id: Cow::Borrowed("tunnel_id"),
            label: Cow::Borrowed("隧道 ID"),
            kind: BotConfigFieldKind::Text,
            secret: true,
            required: true,
            default: None,
        },
        BotConfigField {
            id: Cow::Borrowed("runtime_key"),
            label: Cow::Borrowed("隧道运行密钥"),
            kind: BotConfigFieldKind::Text,
            secret: true,
            required: true,
            default: None,
        },
        BotConfigField {
            id: Cow::Borrowed("local_port"),
            label: Cow::Borrowed("本地 MCP 端口（0 为自动）"),
            kind: BotConfigFieldKind::Port,
            secret: false,
            required: false,
            default: Some(BotConfigValue::Port(0)),
        },
        BotConfigField {
            id: Cow::Borrowed("bearer_token"),
            label: Cow::Borrowed("本地 MCP Bearer Token"),
            kind: BotConfigFieldKind::Text,
            secret: true,
            required: false,
            default: None,
        },
        BotConfigField {
            default: Some(BotConfigValue::Text(DOT_WEB_URL.into())),
            ..WEB_URL_FIELD
        },
    ]
});

const MAX_RETRIES: u32 = 5;
const RETRY_DELAY: Duration = Duration::from_millis(500);
const PROBE_INTERVAL: Duration = Duration::from_secs(2);
const CONNECTED_PROBE_INTERVAL: Duration = Duration::from_secs(15);

pub struct DotBotAdapter {
    runtime: Arc<TetherRuntime>,
    binary: PathBuf,
    status: watch::Sender<BotStatus>,
    notifications: McpNotifications,
    connection: Mutex<Option<BotConnection>>,
}

impl DotBotAdapter {
    pub fn new(runtime: Arc<TetherRuntime>) -> Self {
        let binary = [
            "/opt/homebrew/bin/tunnel-client",
            "/usr/local/bin/tunnel-client",
        ]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("tunnel-client"));
        Self::with_binary(runtime, binary)
    }

    pub fn with_binary(runtime: Arc<TetherRuntime>, binary: impl Into<PathBuf>) -> Self {
        Self {
            runtime,
            binary: binary.into(),
            status: watch::channel(BotStatus {
                bot_id: DOT.id.as_ref().into(),
                display_name: DOT.display_name.as_ref().into(),
                state: BotConnectionState::Disconnected,
                detail: None,
            })
            .0,
            notifications: McpNotifications::default(),
            connection: Mutex::new(None),
        }
    }
}

#[async_trait]
impl BotAdapter for DotBotAdapter {
    fn descriptor(&self) -> &BotDescriptor {
        &DOT
    }

    fn subscribe_status(&self) -> watch::Receiver<BotStatus> {
        self.status.subscribe()
    }

    async fn connect(self: Arc<Self>, config: BotConfig) -> Result<(), BotError> {
        let mut connection = self.connection.lock().await;
        if connection
            .as_ref()
            .is_some_and(|active| !active.task.is_finished())
        {
            return Ok(());
        }
        let result: Result<BotConnection, BotError> = async {
            let tunnel_id = config
                .secret("tunnel_id")
                .filter(|id| {
                    id.strip_prefix("tunnel_").is_some_and(|suffix| {
                        suffix.len() == 32
                            && suffix
                                .bytes()
                                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                    })
                })
                .ok_or_else(|| {
                    BotError::InvalidConfig("隧道 ID 应为 tunnel_ 加 32 位小写十六进制字符".into())
                })?;
            let runtime_key = config
                .secret("runtime_key")
                .filter(|key| !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_graphic()))
                .ok_or_else(|| BotError::InvalidConfig("隧道运行密钥格式不正确".into()))?;
            let directory = tempfile::Builder::new()
                .prefix("tether-dot-")
                .tempdir()
                .map_err(tunnel_io)?;
            let config_path = directory.path().join("config.yaml");
            // 显式提供空配置，隔离用户自行安装的 tunnel-client profiles。
            tokio::fs::write(&config_path, "{}\n")
                .await
                .map_err(tunnel_io)?;

            let adapter = Arc::downgrade(&self);
            let mut options =
                McpServerOptions::new(DOT.id.as_ref(), config.port("local_port").unwrap_or(0));
            options.bearer_token = config.secret("bearer_token").map(str::to_owned);
            options.bind_events(
                &config,
                crate::mcp_events::hash(
                    [
                        tunnel_id,
                        runtime_key,
                        options.bearer_token.as_deref().unwrap_or_default(),
                    ]
                    .join("\0"),
                ),
            );
            options.notifications = self.notifications.clone();
            options.on_event = Some(Arc::new(move |event| {
                if let Some(adapter) = adapter.upgrade() {
                    adapter.push_event(event)?;
                }
                Ok(())
            }));
            let mcp = McpServer::start(self.runtime.clone(), options).await?;
            set_status(
                &self.status,
                BotConnectionState::LocalReady,
                Some(format!(
                    "本地 MCP 已监听 {}，正在启动隧道",
                    mcp.local_addr()
                )),
            );

            let tunnel = Tunnel {
                binary: self.binary.clone(),
                config_path,
                health_path: directory.path().join("health-url"),
                _directory: directory,
                endpoint: mcp.endpoint(),
                tunnel_id: tunnel_id.into(),
                runtime_key: runtime_key.into(),
                authorization: config
                    .secret("bearer_token")
                    .map(|token| format!("Bearer {token}")),
            };
            let stop = CancellationToken::new();
            let task = tokio::spawn(tunnel.supervise(mcp, stop.clone(), self.status.clone()));
            Ok(BotConnection { stop, task })
        }
        .await;
        match result {
            Ok(active) => {
                *connection = Some(active);
                Ok(())
            }
            Err(error) => {
                set_status(
                    &self.status,
                    BotConnectionState::Error,
                    Some(error.to_string()),
                );
                Err(error)
            }
        }
    }

    async fn disconnect(&self) -> Result<(), BotError> {
        let mut connection = self.connection.lock().await;
        let result = BotConnection::disconnect(&mut connection).await;
        set_status(&self.status, BotConnectionState::Disconnected, None);
        result
    }

    fn push_event(&self, event: &SessionEvent) -> Result<(), BotError> {
        self.notifications.publish(event);
        Ok(())
    }
}

struct Tunnel {
    binary: PathBuf,
    config_path: PathBuf,
    health_path: PathBuf,
    _directory: tempfile::TempDir,
    endpoint: String,
    tunnel_id: String,
    runtime_key: String,
    authorization: Option<String>,
}

impl Tunnel {
    async fn supervise(
        self,
        mcp: McpServer,
        stop: CancellationToken,
        status: watch::Sender<BotStatus>,
    ) -> Result<(), BotError> {
        for attempt in 0..=MAX_RETRIES {
            let failure = match self.run_once(&stop, &status).await {
                Some(failure) => failure,
                None => break,
            };
            if attempt == MAX_RETRIES {
                set_status(
                    &status,
                    BotConnectionState::Error,
                    Some(format!("{failure}，已用尽 {MAX_RETRIES} 次自动重连")),
                );
                break;
            }
            let delay = RETRY_DELAY * (1 << attempt);
            set_status(
                &status,
                BotConnectionState::LocalReady,
                Some(format!(
                    "{failure}，{:.1} 秒后重连（{}/{MAX_RETRIES}）",
                    delay.as_secs_f64(),
                    attempt + 1
                )),
            );
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = tokio::time::sleep(delay) => {}
            }
        }
        mcp.shutdown().await
    }

    /// 返回隧道退出详情，主动断开时返回 None。
    async fn run_once(
        &self,
        stop: &CancellationToken,
        status: &watch::Sender<BotStatus>,
    ) -> Option<String> {
        match tokio::fs::remove_file(&self.health_path).await {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Some(tunnel_io(error).to_string()),
        }
        let mut command = tokio::select! {
            biased;
            _ = stop.cancelled() => return None,
            command = tunnel::command(&self.binary) => command,
        };
        command
            .arg("run")
            .arg("--config")
            .arg(&self.config_path)
            .arg("--control-plane.tunnel-id")
            .arg(&self.tunnel_id)
            .args(["--control-plane.api-key", "env:CONTROL_PLANE_API_KEY"])
            .arg("--mcp.server-url")
            .arg(format!("channel=main,url={}", self.endpoint))
            .args(["--health.listen-addr", "127.0.0.1:0"])
            .arg("--health.url-file")
            .arg(&self.health_path)
            .env("CONTROL_PLANE_API_KEY", &self.runtime_key);
        if let Some(authorization) = &self.authorization {
            command
                .args([
                    "--mcp.extra-headers",
                    "Authorization:env:TETHER_MCP_AUTHORIZATION",
                ])
                .args([
                    "--mcp.discovery-extra-headers",
                    "Authorization:env:TETHER_MCP_AUTHORIZATION",
                ])
                .env("TETHER_MCP_AUTHORIZATION", authorization);
        }
        let http = match reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
        {
            Ok(client) => client,
            Err(error) => return Some(format!("无法初始化隧道健康探测（{error}）")),
        };
        let mut child = match TunnelProcess::spawn(command) {
            Ok(child) => child,
            Err(error) => return Some(format!("无法启动 tunnel-client（{error}）")),
        };
        // 持续等待本次启动的子进程，退出优先于探测结果，替代 health --pid。
        let pid = child.pid();
        let mut next_probe = Instant::now();
        let failure = loop {
            let (started_at, health) = tokio::select! {
                biased;
                _ = stop.cancelled() => break None,
                exit = child.wait() => break Some(match exit {
                    Ok(exit) => format!("tunnel-client 已退出（{exit}）"),
                    Err(error) => format!("无法等待 tunnel-client 进程 {pid} 退出（{error}）"),
                }),
                result = async {
                    sleep_until(next_probe).await;
                    let started_at = Instant::now();
                    let health = tokio::time::timeout(
                        Duration::from_secs(2), probe_health(&http, &self.health_path),
                    ).await.ok().flatten();
                    (started_at, health)
                } => result,
            };
            let (state, detail) = match health {
                Some((true, address)) => (
                    BotConnectionState::Connected,
                    format!("已连接控制面 · 隧道面板 http://{address}/ui"),
                ),
                Some((false, _)) => (
                    BotConnectionState::LocalReady,
                    "等待 OpenAI 控制面成功轮询".into(),
                ),
                _ => (
                    BotConnectionState::LocalReady,
                    "等待 tunnel-client 就绪".into(),
                ),
            };
            next_probe = started_at
                + if state == BotConnectionState::Connected {
                    CONNECTED_PROBE_INTERVAL
                } else {
                    PROBE_INTERVAL
                };
            set_status(status, state, Some(detail));
        };
        let _ = child.cleanup().await;
        failure
    }
}

// 与 tunnel-client health --require-control-plane-poll 一致，两个本地端点就绪后
// 还需 /metrics 中首次成功轮询的时间戳为正。缺失或无法读取指标时仅报告本地就绪。
async fn probe_health(http: &reqwest::Client, health_path: &Path) -> Option<(bool, SocketAddrV4)> {
    let url = tokio::fs::read_to_string(health_path).await.ok()?;
    let address: SocketAddrV4 = url
        .trim()
        .strip_prefix("http://")?
        .trim_end_matches('/')
        .parse()
        .ok()?;
    if *address.ip() != Ipv4Addr::LOCALHOST || address.port() == 0 {
        return None;
    }
    for path in ["healthz", "readyz"] {
        let response = http
            .get(format!("http://{address}/{path}"))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.bytes().await.ok()?;
    }
    let polled = match http.get(format!("http://{address}/metrics")).send().await {
        Ok(response) if response.status() == reqwest::StatusCode::OK => {
            response.text().await.is_ok_and(|metrics| {
                metrics
                    .lines()
                    .find_map(|line| {
                        let mut fields = line.split_whitespace();
                        let metric = fields.next()?.split('{').next()?;
                        if metric != "commands_poll_last_successful_timestamp_seconds" {
                            return None;
                        }
                        fields.next_back()?.parse::<f64>().ok()
                    })
                    .is_some_and(|at| at.is_finite() && at > 0.0)
            })
        }
        _ => false,
    };
    Some((polled, address))
}

fn tunnel_io(error: io::Error) -> BotError {
    BotError::ConnectionFailed(format!("隧道运行目录不可用（{error}）"))
}
