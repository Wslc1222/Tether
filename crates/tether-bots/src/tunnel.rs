use crate::proxy::tunnel_proxy_environment;
use crate::{
    mcp::{McpNotifications, McpServer, McpServerOptions},
    set_status, BotConfig, BotConnection, BotConnectionState, BotDescriptor, BotError, BotStatus,
};
use std::{
    env,
    ffi::OsStr,
    io,
    process::{ExitStatus, Stdio},
};
use std::{
    future::{self, Future},
    sync::Arc,
};
use tether_core::TetherRuntime;
use tokio::process::{Child, Command};
use tokio::sync::{watch, Mutex, Notify};
use tokio_util::sync::CancellationToken;
use url::Url;

/// 只给隧道子进程配置代理，不修改系统或主进程环境。
pub(crate) async fn command(program: impl AsRef<OsStr>) -> Command {
    let proxy = tunnel_proxy_environment().await;
    let mut command = Command::new(program);
    command
        .env_clear()
        .envs(env::vars_os().filter(|(key, _)| {
            key.to_str().is_some_and(|key| {
                matches!(key, "PATH" | "HOME" | "TMPDIR" | "LANG") || key.starts_with("LC_")
            })
        }))
        .envs(proxy);
    command
}

pub(crate) struct TunnelProcess {
    child: Child,
    #[cfg(unix)]
    group: Option<u32>,
}

impl TunnelProcess {
    pub(crate) fn spawn(mut command: Command) -> io::Result<Self> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let child = command.spawn()?;
        Ok(Self {
            #[cfg(unix)]
            group: child.id(),
            child,
        })
    }

    pub(crate) fn pid(&self) -> u32 {
        self.child.id().expect("新启动的隧道进程尚未回收")
    }

    pub(crate) async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait().await
    }

    pub(crate) async fn cleanup(mut self) -> io::Result<()> {
        self.kill_group();
        if self.child.id().is_some() {
            self.child.kill().await?;
        }
        Ok(())
    }

    fn kill_group(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            // 守护进程先退出时也要清理组内的后代进程。
            unsafe { libc::killpg(group as libc::pid_t, libc::SIGKILL) };
        }
    }
}

impl Drop for TunnelProcess {
    fn drop(&mut self) {
        self.kill_group();
    }
}

/// 由外置隧道转发回环 MCP，首个通过鉴权的成功请求标记为已连接。
pub(crate) struct TunnelBridge {
    runtime: Arc<TetherRuntime>,
    pub(crate) status: watch::Sender<BotStatus>,
    pub(crate) notifications: McpNotifications,
    connection: Mutex<Option<BotConnection>>,
}

impl TunnelBridge {
    pub(crate) fn new(runtime: Arc<TetherRuntime>, descriptor: &BotDescriptor) -> Self {
        Self {
            runtime,
            status: watch::channel(BotStatus {
                bot_id: descriptor.id.as_ref().into(),
                display_name: descriptor.display_name.as_ref().into(),
                state: BotConnectionState::Disconnected,
                detail: None,
            })
            .0,
            notifications: McpNotifications::default(),
            connection: Mutex::new(None),
        }
    }

    pub(crate) async fn connect(
        &self,
        config: &BotConfig,
        stop: CancellationToken,
        prepare: impl Future<Output = Result<(McpServerOptions, Option<Url>), BotError>>,
    ) -> Result<(), BotError> {
        let mut connection = self.connection.lock().await;
        if let Some(active) = connection.as_mut() {
            if !active.task.is_finished()
                && !active.stop.is_cancelled()
                && self.status.borrow().state != BotConnectionState::Error
            {
                return Ok(());
            }
            let _ = (&mut active.task).await;
            *connection = None;
        }
        let result: Result<BotConnection, BotError> = async {
            let (mut options, public) = prepare.await?;
            if config.binding.is_cancelled() {
                return Err(BotError::InvalidConfig("凭据已变更，请重新连接".into()));
            }
            if let Some(url) = &public {
                options.allowed_origins.push(url.origin().ascii_serialization());
            }
            let external = if let Some(value) = config.text("tunnel_command").map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let argv = shlex::split(value)
                    .filter(|args| args.first().is_some_and(|program| !program.trim().is_empty()))
                    .ok_or_else(|| BotError::InvalidConfig("外置隧道启动命令格式不正确".into()))?;
                let mut command = command(&argv[0]).await;
                command.args(&argv[1..]);
                Some(command)
            } else {
                None
            };

            let observed = Arc::new(Notify::new());
            let request = observed.clone();
            options.on_request = Some(Arc::new(move || request.notify_one()));
            options.notifications = self.notifications.clone();
            let mcp = McpServer::start(self.runtime.clone(), options).await?;
            let mut tunnel = if let Some(mut command) = external {
                command.env("TETHER_MCP_BASE_URL", format!("http://{}", mcp.local_addr()));
                match TunnelProcess::spawn(command) {
                    Ok(child) => Some(child),
                    Err(error) => {
                        let _ = mcp.shutdown().await;
                        return Err(BotError::ConnectionFailed(format!("无法启动外置隧道（{error}）")));
                    }
                }
            } else {
                None
            };
            let mut detail = format!("本地 MCP 已监听 {}", mcp.endpoint());
            if let Some(public) = public {
                detail.push_str(&format!(" · 公网 MCP {public}"));
            }
            set_status(&self.status, BotConnectionState::LocalReady, Some(detail.clone()));
            let status = self.status.clone();
            let cancel = stop.clone();
            let task = tokio::spawn(async move {
                let failure = {
                    let exit = async {
                        match tunnel.as_mut() {
                            Some(child) => child.wait().await,
                            None => future::pending().await,
                        }
                    };
                    tokio::pin!(exit);
                    let mut connected = false;
                    loop {
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => break None,
                            exit = &mut exit => break Some(match exit {
                                Ok(exit) => format!("外置隧道已退出（{exit}）"),
                                Err(error) => format!("无法等待外置隧道退出（{error}）"),
                            }),
                            _ = observed.notified(), if !connected => {
                                connected = true;
                                set_status(&status, BotConnectionState::Connected, Some(detail.clone()));
                            }
                        }
                    }
                };
                let cleanup = if let Some(child) = tunnel {
                    child.cleanup().await.map_err(|error| {
                        BotError::ConnectionFailed(format!("无法清理外置隧道（{error}）"))
                    })
                } else {
                    Ok(())
                };
                let shutdown = mcp.shutdown().await;
                if let Some(message) = failure {
                    set_status(&status, BotConnectionState::Error, Some(message));
                }
                cleanup.and(shutdown)
            });
            Ok(BotConnection { stop, task })
        }.await;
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

    pub(crate) async fn disconnect(&self) -> Result<(), BotError> {
        let mut connection = self.connection.lock().await;
        let result = BotConnection::disconnect(&mut connection).await;
        set_status(&self.status, BotConnectionState::Disconnected, None);
        result
    }
}
