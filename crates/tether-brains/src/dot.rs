use crate::{
    mcp::{McpNotifications, McpServer, McpServerOptions},
    proxy::tunnel_proxy_environment,
    BrainAdapter, BrainConfig, BrainConfigField, BrainConfigFieldKind, BrainConfigValue,
    BrainConnectionState, BrainDescriptor, BrainError, BrainStatus,
};
use async_trait::async_trait;
use serde::Deserialize;
use std::{
    env, io,
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tether_core::{SessionEvent, TetherRuntime};
use tokio::{
    process::Command,
    sync::{watch, Mutex},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

#[cfg(all(test, unix))]
mod tests;

const DOT: BrainDescriptor = BrainDescriptor {
    id: "dot",
    display_name: "OpenAI Dot",
    fields: &[
        BrainConfigField {
            id: "tunnel_id",
            label: "隧道 ID",
            kind: BrainConfigFieldKind::Text,
            secret: true,
            required: true,
            default: None,
        },
        BrainConfigField {
            id: "runtime_key",
            label: "隧道运行密钥",
            kind: BrainConfigFieldKind::Text,
            secret: true,
            required: true,
            default: None,
        },
        BrainConfigField {
            id: "local_port",
            label: "本地 MCP 端口（0 为自动）",
            kind: BrainConfigFieldKind::Port,
            secret: false,
            required: false,
            default: Some(BrainConfigValue::Port(0)),
        },
        BrainConfigField {
            id: "bearer_token",
            label: "本地 MCP Bearer Token",
            kind: BrainConfigFieldKind::Text,
            secret: true,
            required: false,
            default: None,
        },
    ],
};

const MAX_RETRIES: u32 = 5;
const RETRY_DELAY: Duration = Duration::from_millis(500);
const PROBE_INTERVAL: Duration = Duration::from_secs(2);
// 官方默认长轮询等待 30 秒，允许两个等待周期和短暂的网络波动。
const MAX_POLL_AGE_SECS: f64 = 90.0;

pub struct DotBrainAdapter {
    runtime: Arc<TetherRuntime>,
    binary: PathBuf,
    status: watch::Sender<BrainStatus>,
    notifications: McpNotifications,
    connection: Mutex<Option<DotConnection>>,
}

impl DotBrainAdapter {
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
            status: watch::channel(BrainStatus {
                brain_id: DOT.id.into(),
                display_name: DOT.display_name.into(),
                state: BrainConnectionState::Disconnected,
                detail: None,
            })
            .0,
            notifications: McpNotifications::default(),
            connection: Mutex::new(None),
        }
    }
}

struct DotConnection {
    stop: CancellationToken,
    task: JoinHandle<Result<(), BrainError>>,
}

impl Drop for DotConnection {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[async_trait]
impl BrainAdapter for DotBrainAdapter {
    fn descriptor(&self) -> &'static BrainDescriptor {
        &DOT
    }

    fn subscribe_status(&self) -> watch::Receiver<BrainStatus> {
        self.status.subscribe()
    }

    async fn connect(self: Arc<Self>, config: BrainConfig) -> Result<(), BrainError> {
        let mut connection = self.connection.lock().await;
        if connection
            .as_ref()
            .is_some_and(|active| !active.task.is_finished())
        {
            return Ok(());
        }
        let result: Result<DotConnection, BrainError> = async {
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
                    BrainError::InvalidConfig(
                        "隧道 ID 应为 tunnel_ 加 32 位小写十六进制字符".into(),
                    )
                })?;
            let runtime_key = config
                .secret("runtime_key")
                .filter(|key| !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_graphic()))
                .ok_or_else(|| BrainError::InvalidConfig("隧道运行密钥格式不正确".into()))?;
            let directory = tempfile::Builder::new()
                .prefix("tether-dot-")
                .tempdir()
                .map_err(tunnel_io)?;
            let config_path = directory.path().join("config.yaml");
            // 显式提供空配置，隔离用户自行安装的 tunnel-client profiles。
            tokio::fs::write(&config_path, "{}\n")
                .await
                .map_err(tunnel_io)?;

            let observed = Arc::new(AtomicBool::new(false));
            let observe = observed.clone();
            let adapter = Arc::downgrade(&self);
            let mut options = McpServerOptions::new(DOT.id, config.port("local_port").unwrap_or(0));
            options.bearer_token = config.secret("bearer_token").map(str::to_owned);
            options.notifications = self.notifications.clone();
            options.on_request = Some(Arc::new(move || observe.store(true, Ordering::Relaxed)));
            options.on_event = Some(Arc::new(move |event| {
                if let Some(adapter) = adapter.upgrade() {
                    adapter.push_event(event)?;
                }
                Ok(())
            }));
            let mcp = McpServer::start(self.runtime.clone(), options).await?;
            set_status(
                &self.status,
                BrainConnectionState::LocalReady,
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
            let task =
                tokio::spawn(tunnel.supervise(mcp, stop.clone(), self.status.clone(), observed));
            Ok(DotConnection { stop, task })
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
                    BrainConnectionState::Error,
                    Some(error.to_string()),
                );
                Err(error)
            }
        }
    }

    async fn disconnect(&self) -> Result<(), BrainError> {
        let mut connection = self.connection.lock().await;
        let result = if let Some(active) = connection.as_mut() {
            active.stop.cancel();
            match (&mut active.task).await {
                Ok(result) => result,
                Err(_) => Err(BrainError::ConnectionFailed("隧道监督任务异常退出".into())),
            }
        } else {
            Ok(())
        };
        *connection = None;
        set_status(&self.status, BrainConnectionState::Disconnected, None);
        result
    }

    fn push_event(&self, event: &SessionEvent) -> Result<(), BrainError> {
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
        status: watch::Sender<BrainStatus>,
        observed: Arc<AtomicBool>,
    ) -> Result<(), BrainError> {
        for attempt in 0..=MAX_RETRIES {
            let failure = match self.run_once(&stop, &status, &observed).await {
                Some(failure) => failure,
                None => break,
            };
            if attempt == MAX_RETRIES {
                set_status(
                    &status,
                    BrainConnectionState::Error,
                    Some(format!("{failure}，已用尽 {MAX_RETRIES} 次自动重连")),
                );
                break;
            }
            let delay = RETRY_DELAY * (1 << attempt);
            set_status(
                &status,
                BrainConnectionState::LocalReady,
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
        status: &watch::Sender<BrainStatus>,
        observed: &AtomicBool,
    ) -> Option<String> {
        match tokio::fs::remove_file(&self.health_path).await {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Some(tunnel_io(error).to_string()),
        }
        let proxy = tokio::select! {
            biased;
            _ = stop.cancelled() => return None,
            proxy = tunnel_proxy_environment() => proxy,
        };
        let mut command = Command::new(&self.binary);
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
            .env_clear()
            .envs(env::vars_os().filter(|(key, _)| {
                key.to_str().is_some_and(|key| {
                    matches!(key, "PATH" | "HOME" | "TMPDIR" | "LANG") || key.starts_with("LC_")
                })
            }))
            .envs(proxy)
            .env("CONTROL_PLANE_API_KEY", &self.runtime_key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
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
        #[cfg(unix)]
        command.process_group(0);
        observed.store(false, Ordering::Relaxed);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return Some(format!("无法启动 tunnel-client（{error}）")),
        };
        let pid = child.id().expect("新启动的隧道进程尚未回收");
        let mut interval = tokio::time::interval(PROBE_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let failure = loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => break None,
                exit = child.wait() => break Some(match exit {
                    Ok(exit) => format!("tunnel-client 已退出（{exit}）"),
                    Err(error) => format!("无法等待 tunnel-client 退出（{error}）"),
                }),
                _ = interval.tick() => {
                    let health = tokio::select! {
                        biased;
                        _ = stop.cancelled() => break None,
                        health = probe_health(&self.binary, &self.health_path, pid) => health,
                    };
                    let (state, detail) = match health {
                        Some(health) if health.healthz.ok && health.readyz.ok => {
                            if !health.has_recent_poll() {
                                (BrainConnectionState::LocalReady, "等待 OpenAI 控制面成功轮询")
                            } else if !observed.load(Ordering::Relaxed) {
                                (BrainConnectionState::LocalReady, "等待隧道访问本地 MCP")
                            } else {
                                (BrainConnectionState::Connected, "隧道健康，已收到成功轮询与 MCP 请求")
                            }
                        }
                        _ => (BrainConnectionState::LocalReady, "等待 tunnel-client 就绪"),
                    };
                    set_status(status, state, Some(detail.into()));
                }
            }
        };
        #[cfg(unix)]
        // 独立进程组也覆盖守护进程提前退出时遗留的子进程。
        unsafe {
            libc::killpg(pid as libc::pid_t, libc::SIGKILL);
        }
        if child.id().is_some() {
            let _ = child.kill().await;
        }
        failure
    }
}

#[derive(Deserialize)]
struct HealthStatus {
    healthz: Check,
    readyz: Check,
    control_plane_poll: Option<PollCheck>,
}

#[derive(Deserialize)]
struct Check {
    ok: bool,
}

#[derive(Deserialize)]
struct PollCheck {
    ok: bool,
    value: Option<f64>,
}

impl HealthStatus {
    fn has_recent_poll(&self) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64();
        self.control_plane_poll.as_ref().is_some_and(|poll| {
            poll.ok
                && poll
                    .value
                    .is_some_and(|stamp| (0.0..=MAX_POLL_AGE_SECS).contains(&(now - stamp)))
        })
    }
}

async fn probe_health(binary: &Path, health_path: &Path, pid: u32) -> Option<HealthStatus> {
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
    let mut command = Command::new(binary);
    command
        .args([
            "health",
            "--port",
            &address.port().to_string(),
            "--pid",
            &pid.to_string(),
            "--require-control-plane-poll",
            "--json",
        ])
        .env_clear()
        .env("NO_PROXY", "127.0.0.1,localhost,::1")
        .env("no_proxy", "127.0.0.1,localhost,::1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(path) = env::var_os("PATH") {
        command.env("PATH", path);
    }
    // health 在暂未完成首次轮询时仍返回 JSON，退出码为 2。
    let output = tokio::time::timeout(Duration::from_secs(2), command.output())
        .await
        .ok()?
        .ok()?;
    serde_json::from_slice(&output.stdout).ok()
}

fn set_status(
    status: &watch::Sender<BrainStatus>,
    state: BrainConnectionState,
    detail: Option<String>,
) {
    status.send_if_modified(|current| {
        if current.state == state && current.detail == detail {
            return false;
        }
        current.state = state;
        current.detail = detail;
        true
    });
}

fn tunnel_io(error: io::Error) -> BrainError {
    BrainError::ConnectionFailed(format!("隧道运行目录不可用（{error}）"))
}
