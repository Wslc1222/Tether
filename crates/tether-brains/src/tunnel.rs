use crate::proxy::tunnel_proxy_environment;
use std::{
    env,
    ffi::OsStr,
    io,
    process::{ExitStatus, Stdio},
};
use tokio::process::{Child, Command};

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
