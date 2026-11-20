use crate::RunnerError;
use std::{
    io,
    process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

/// 由运行时触发，Runner 也可用它在自定义等待期间检查取消状态。
#[derive(Clone, Default)]
pub struct CancellationToken(Arc<Mutex<Execution>>);

#[derive(Default)]
struct Execution {
    cancelled: bool,
    child: Option<Child>,
    cancel_grace: Duration,
}

impl CancellationToken {
    pub fn is_cancelled(&self) -> bool {
        self.0.lock().unwrap().cancelled
    }

    pub fn cancel(&self) {
        let mut execution = self.0.lock().unwrap();
        if execution.cancelled {
            return;
        }
        execution.cancelled = true;
        let grace = execution.cancel_grace;
        let Some(child) = &mut execution.child else {
            return;
        };
        if !grace.is_zero() {
            let state = self.0.clone();
            if thread::Builder::new()
                .spawn(move || {
                    thread::sleep(grace);
                    if let Some(child) = &mut state.lock().unwrap().child {
                        kill_process_group(child);
                    }
                })
                .is_ok()
            {
                return;
            }
        }
        kill_process_group(child);
    }
}

/// 即使 Runner 提前返回或读写阻塞，取消仍可终止独立进程组。
pub(crate) struct CliProcess<'a> {
    cancellation: &'a CancellationToken,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
}

impl<'a> CliProcess<'a> {
    pub fn spawn(
        mut command: Command,
        cancellation: &'a CancellationToken,
        cancel_grace: Duration,
    ) -> Result<Option<Self>, RunnerError> {
        let mut execution = cancellation.0.lock().unwrap();
        if execution.cancelled {
            return Ok(None);
        }
        command.stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn().map_err(|error| {
            RunnerError::SpawnFailed(format!(
                "{}: {error}",
                command.get_program().to_string_lossy()
            ))
        })?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        execution.child = Some(child);
        execution.cancel_grace = cancel_grace;
        Ok(Some(Self {
            cancellation,
            stdin,
            stdout,
        }))
    }

    /// 关闭 stdin，给 CLI 时间完成正常退出。超时后由 Drop 终止并回收进程。
    pub fn wait_for_exit(mut self, timeout: Duration) -> io::Result<Option<ExitStatus>> {
        drop(self.stdin.take());
        let start = Instant::now();
        loop {
            {
                let mut execution = self.cancellation.0.lock().unwrap();
                let child = execution.child.as_mut().expect("子进程尚未回收");
                if let Some(status) = child.try_wait()? {
                    execution.child = None;
                    return Ok(Some(status));
                }
            }
            let remaining = timeout.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Ok(None);
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }
}

impl Drop for CliProcess<'_> {
    fn drop(&mut self) {
        if let Some(mut child) = self.cancellation.0.lock().unwrap().child.take() {
            kill_process_group(&mut child);
            let _ = child.wait();
        }
    }
}

fn kill_process_group(child: &mut Child) {
    #[cfg(unix)]
    {
        // 子进程启动时已独立成组，且在持锁期间尚未回收进程 ID。
        if unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) } == 0 {
            return;
        }
    }
    let _ = child.kill();
}

#[cfg(all(test, unix))]
#[test]
fn cancellation_closes_stdout_held_by_child_and_descendant() {
    use std::{
        io::{BufRead, BufReader},
        sync::mpsc,
    };

    for grace in [Duration::ZERO, Duration::from_millis(50)] {
        let cancellation = CancellationToken::default();
        let worker_cancellation = cancellation.clone();
        let (ready, started) = mpsc::channel();
        let (finished, cleanup) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", "sleep 10 & printf 'ready\\n'; wait"])
                .stdin(Stdio::null());
            let mut process = CliProcess::spawn(command, &worker_cancellation, grace)
                .unwrap()
                .unwrap();
            let mut output = BufReader::new(process.stdout.as_mut().unwrap());
            let mut line = String::new();
            output.read_line(&mut line).unwrap();
            assert_eq!(line, "ready\n");
            ready.send(()).unwrap();
            assert_eq!(output.read_line(&mut line).unwrap(), 0);
            let status = process
                .wait_for_exit(Duration::from_secs(1))
                .unwrap()
                .unwrap();
            finished.send(status.success()).unwrap();
        });
        started.recv_timeout(Duration::from_secs(3)).unwrap();
        cancellation.cancel();
        assert!(!cleanup.recv_timeout(Duration::from_secs(3)).unwrap());
        worker.join().unwrap();

        let command = Command::new("/不存在的程序");
        assert!(CliProcess::spawn(command, &cancellation, grace)
            .unwrap()
            .is_none());
    }
}
