use super::{PluginChange, PluginState, PluginView, LOG_MESSAGE_BYTES};
use crate::{HostToPlugin, PluginManifest, PluginPermission, PluginToHost, RefreshTarget};
use std::collections::BTreeSet;
use std::{future::Future, io, path::Path, process::Stdio, sync::Arc, time::Duration};
use tether_core::{RuntimeError, SessionOrigin, TetherRuntime};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    sync::mpsc,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

const MAX_LINE_BYTES: usize = 1024 * 1024;
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);
const SHUTDOWN_GRACE: Duration = Duration::from_millis(350);

pub(super) struct PluginChild {
    child: Child,
    #[cfg(unix)]
    group: Option<u32>,
}

impl PluginChild {
    pub(super) fn spawn(path: &Path, argv: &[String]) -> io::Result<Self> {
        let (program, args) = argv.split_first().expect("清单已校验启动命令");
        let directory = path.parent().expect("清单位于已发现的插件目录");
        let program = Path::new(program);
        let executable = if program.is_relative() && program.components().count() > 1 {
            directory.join(program)
        } else {
            program.to_path_buf()
        };
        let mut command = Command::new(executable);
        command
            .args(args)
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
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

    pub(super) fn pid(&self) -> u32 {
        self.child.id().expect("新创建的插件进程尚未回收")
    }

    pub(super) async fn supervise(
        mut self,
        manifest: PluginManifest,
        view: Arc<PluginView>,
        runtime: Arc<TetherRuntime>,
        (init, inbox): (HostToPlugin, mpsc::Receiver<HostToPlugin>),
        stop: CancellationToken,
    ) {
        let stdin = self.child.stdin.take().expect("已配置 stdin 管道");
        let stdout = self.child.stdout.take().expect("已配置 stdout 管道");
        let stderr = self.child.stderr.take().expect("已配置 stderr 管道");
        let exited = CancellationToken::new();
        let mut tail = Vec::new();
        let lifecycle = async {
            let writer = write_messages(stdin, inbox, init, &stop);
            tokio::pin!(writer);
            let (exit, write_error) = tokio::select! {
                biased;
                _ = stop.cancelled() => {
                    let result = timeout(SHUTDOWN_GRACE, async {
                        let _ = (&mut writer).await;
                        self.child.wait().await
                    }).await;
                    (result.ok(), None)
                }
                exit = self.child.wait() => (Some(exit), None),
                written = &mut writer => {
                    // 管道可能随插件崩溃而先关闭，给退出码和 stderr 留出收集时间。
                    (timeout(SHUTDOWN_GRACE, self.child.wait()).await.ok(), written.err())
                }
            };
            self.kill_group();
            if self.child.id().is_some() {
                let _ = self.child.kill().await;
            }
            exited.cancel();
            (exit, write_error)
        };
        let (result, stdout, _) = tokio::join!(
            lifecycle,
            drain_after_exit(
                &exited,
                read_stdout(stdout, &manifest, &view, &runtime, &stop)
            ),
            drain_after_exit(&exited, read_stderr(stderr, &mut tail)),
        );
        if let Some(Err(error)) = stdout {
            view.log("error", format!("无法读取插件 stdout（{error}）"));
        }
        let (exit, write_error) = result;
        let failure = match exit {
            Some(Ok(exit)) if exit.success() => None,
            Some(Ok(exit)) => Some(format!("插件进程已退出（{exit}）")),
            Some(Err(error)) => Some(format!("无法等待插件退出（{error}）")),
            None => write_error.map(|error| format!("无法写入插件 stdin（{error}）")),
        };
        match failure.filter(|_| !stop.is_cancelled()) {
            Some(mut message) => {
                let stderr = String::from_utf8_lossy(&tail);
                if !view.data.lock().unwrap().received_secrets && !stderr.trim().is_empty() {
                    message.push_str(" · stderr：");
                    message.push_str(stderr.trim());
                }
                view.finish(PluginState::Crashed { message });
            }
            None => view.finish(PluginState::Stopped),
        }
    }

    fn kill_group(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            // 即使组长已经退出，也要关闭后代进程持有的管道。
            unsafe { libc::killpg(group as libc::pid_t, libc::SIGKILL) };
        }
    }
}

impl Drop for PluginChild {
    fn drop(&mut self) {
        self.kill_group();
    }
}

async fn write_messages(
    mut stdin: ChildStdin,
    mut inbox: mpsc::Receiver<HostToPlugin>,
    init: HostToPlugin,
    stop: &CancellationToken,
) -> io::Result<()> {
    write_message(&mut stdin, init).await?;
    loop {
        let message = tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            message = inbox.recv() => match message {
                Some(message) => message,
                None => break,
            },
        };
        write_message(&mut stdin, message).await?;
    }
    write_message(&mut stdin, HostToPlugin::Shutdown).await
}

async fn write_message(stdin: &mut ChildStdin, message: HostToPlugin) -> io::Result<()> {
    let mut line = serde_json::to_vec(&message)?;
    line.push(b'\n');
    timeout(WRITE_TIMEOUT, stdin.write_all(&line)).await?
}

async fn drain_after_exit<T>(
    exited: &CancellationToken,
    reader: impl Future<Output = T>,
) -> Option<T> {
    tokio::pin!(reader);
    tokio::select! {
        result = &mut reader => Some(result),
        _ = exited.cancelled() => timeout(SHUTDOWN_GRACE, reader).await.ok(),
    }
}

async fn read_stderr(mut stderr: ChildStderr, tail: &mut Vec<u8>) {
    let mut chunk = [0; 1024];
    while let Ok(n) = stderr.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        tail.extend_from_slice(&chunk[..n]);
        tail.drain(..tail.len().saturating_sub(LOG_MESSAGE_BYTES));
    }
}

async fn read_stdout(
    stdout: ChildStdout,
    manifest: &PluginManifest,
    view: &Arc<PluginView>,
    runtime: &Arc<TetherRuntime>,
    stop: &CancellationToken,
) -> io::Result<()> {
    let mut stdout = BufReader::new(stdout);
    let mut line = Vec::new();
    let mut discarding = false;
    loop {
        line.clear();
        let count = (&mut stdout)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)
            .await?;
        if count == 0 {
            return Ok(());
        }
        if discarding || count > MAX_LINE_BYTES {
            if !discarding {
                view.log("error", "插件 NDJSON 行超过 1 MiB");
            }
            discarding = !line.ends_with(b"\n");
            continue;
        }
        if !line.ends_with(b"\n") {
            return Ok(());
        }
        match serde_json::from_slice(&line) {
            Ok(PluginToHost::Render { slot, root }) => {
                if manifest.slots.contains(&slot) {
                    view.update(PluginChange::Render(slot), |data| {
                        data.snapshot.views.insert(slot, root);
                    });
                } else {
                    view.log("warning", format!("插件请求渲染未声明的槽位 {slot:?}"));
                }
            }
            Ok(PluginToHost::SetStatusItems { items }) => {
                let mut ids = BTreeSet::new();
                if !manifest.entries.composer_footer {
                    view.log(
                        "warning",
                        "set_status_items 需要启用 entries.composer_footer",
                    );
                } else if items.len() > 4
                    || items
                        .iter()
                        .any(|item| item.id.trim().is_empty() || !ids.insert(&item.id))
                {
                    view.log("warning", "状态项最多 4 个，id 必须非空且唯一");
                } else {
                    view.update(PluginChange::StatusItems, |data| {
                        data.snapshot.status_items = items
                    });
                }
            }
            Ok(PluginToHost::UiEffect { effect }) => {
                if manifest.permits(PluginPermission::UiEffects) && !stop.is_cancelled() {
                    view.update(PluginChange::UiEffect(effect), |_| {});
                } else if !manifest.permits(PluginPermission::UiEffects) {
                    view.log("warning", "插件缺少 ui_effects 权限");
                }
            }
            Ok(PluginToHost::Refresh { target }) => {
                let permission = match &target {
                    RefreshTarget::Account { .. } => PluginPermission::ReadAccounts,
                    RefreshTarget::Runners => PluginPermission::ReadRunners,
                };
                if !manifest.permits(permission) {
                    view.log("warning", "插件缺少刷新目标的读取权限");
                    continue;
                }
                if !stop.is_cancelled() {
                    let runtime = runtime.clone();
                    let sender = view.data.lock().unwrap().sender.clone();
                    tokio::task::spawn_blocking(move || {
                        let update = match target {
                            RefreshTarget::Account { runner_id } => HostToPlugin::AccountUpdated {
                                account: runtime.refresh_account(&runner_id),
                            },
                            RefreshTarget::Runners => HostToPlugin::RunnersUpdated {
                                runners: runtime.detect_runners(),
                            },
                        };
                        if let Some(sender) = sender {
                            let _ = sender.try_send(update);
                        }
                    });
                }
            }
            Ok(PluginToHost::Log { level, message }) => {
                // 子进程持有密钥时，它提供的日志与 stderr 可能包含凭据。
                if !view.data.lock().unwrap().received_secrets {
                    view.log(level, message);
                }
            }
            Ok(PluginToHost::StartSession {
                workspace_id,
                runner_id,
                prompt,
                model,
                thinking_level,
            }) => {
                if !manifest.permits(PluginPermission::DriveSessions) {
                    view.log("warning", "插件缺少 drive_sessions 权限");
                    continue;
                }
                if stop.is_cancelled() {
                    continue;
                }
                let runtime = runtime.clone();
                let sender = format!("plugin:{}", manifest.id);
                let plugin_view = view.clone();
                let result = tokio::task::spawn_blocking(move || {
                    let title: String = prompt
                        .trim()
                        .lines()
                        .next()
                        .ok_or(RuntimeError::EmptyPrompt)?
                        .chars()
                        .take(80)
                        .collect();
                    let session = runtime.create_session(
                        &workspace_id,
                        &runner_id,
                        SessionOrigin::Local,
                        title,
                        model,
                        thinking_level,
                    )?;
                    let mut data = plugin_view.data.lock().unwrap();
                    let request_id = runtime.send_prompt(&session.id, sender, prompt)?;
                    data.owned_requests.insert(request_id);
                    Ok::<(), RuntimeError>(())
                })
                .await;
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        if view.data.lock().unwrap().received_secrets {
                            view.log("error", "插件请求启动会话失败");
                        } else {
                            view.log("error", format!("插件请求启动会话失败（{error}）"));
                        }
                    }
                    Err(_) => view.log("error", "插件的会话启动任务异常退出"),
                }
            }
            Err(_) => view.log("error", "无效的插件 NDJSON"),
        }
    }
}
