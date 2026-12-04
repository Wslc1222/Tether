use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use serde_json::json;
use tether_brains::mcp::{spawn_local_mcp_for_target, McpServer};
use tether_core::{brain_tools::ToolTarget, TetherRuntime};
use uuid::Uuid;

pub(crate) const RUNNER_MCP_CONFIG_ENV: &str = "TETHER_MCP_CONFIG";

/// 宿主为本地执行器启动的回环 MCP 服务及临时 `mcp-cli` 配置文件生命周期句柄。
pub(crate) struct RunnerMcpHandle {
    server: Option<McpServer>,
    config_path: PathBuf,
    runtime: Arc<TetherRuntime>,
}

impl RunnerMcpHandle {
    pub(crate) async fn start(runtime: Arc<TetherRuntime>) -> Result<Self, String> {
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let server = spawn_local_mcp_for_target(
            runtime.clone(),
            "local-runner",
            ToolTarget::Runners,
            Some(token.clone()),
        )
        .await
        .map_err(|error| error.to_string())?;

        let config_path = env::temp_dir().join(format!(
            "tether-runner-mcp-{}-{}.json",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        if let Err(error) = write_mcp_config(&config_path, &server.endpoint(), &token) {
            let _ = server.shutdown().await;
            return Err(error);
        }

        runtime.set_runner_env(
            RUNNER_MCP_CONFIG_ENV,
            config_path.to_string_lossy().into_owned(),
        );
        Ok(Self {
            server: Some(server),
            config_path,
            runtime,
        })
    }

    #[cfg(test)]
    pub(crate) fn config_path(&self) -> &Path {
        &self.config_path
    }

    pub(crate) async fn shutdown(mut self) {
        self.cleanup_env_and_file();
        if let Some(server) = self.server.take() {
            let _ = server.shutdown().await;
        }
    }

    fn cleanup_env_and_file(&self) {
        self.runtime.remove_runner_env(RUNNER_MCP_CONFIG_ENV);
        let _ = fs::remove_file(&self.config_path);
    }
}

impl Drop for RunnerMcpHandle {
    fn drop(&mut self) {
        self.cleanup_env_and_file();
    }
}

fn write_mcp_config(path: &Path, endpoint: &str, token: &str) -> Result<(), String> {
    let payload = serde_json::to_vec_pretty(&json!({
        "mcpServers": {
            "tether": {
                "url": endpoint,
                "headers": {
                    "Authorization": format!("Bearer {token}")
                }
            }
        }
    }))
    .map_err(|error| error.to_string())?;

    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);

    let mut file = options
        .open(path)
        .map_err(|error| format!("写入本地 Runner MCP 配置失败：{error}"))?;
    file.write_all(&payload)
        .and_then(|()| file.flush())
        .map_err(|error| format!("保存本地 Runner MCP 配置失败：{error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tether_core::{
        AccessMode, AgentRunner, CancellationToken, RunnerError, RunnerEvent, RunnerInfo,
        RunnerOutcome, RunnerRequest, SessionOrigin, SqliteStore,
    };

    struct CapturingRunner {
        captured: Arc<Mutex<Option<RunnerRequest>>>,
    }

    impl AgentRunner for CapturingRunner {
        fn id(&self) -> &str {
            "capture"
        }

        fn detect(&self) -> RunnerInfo {
            RunnerInfo {
                id: self.id().into(),
                display_name: "Capture".into(),
                binary_path: None,
                available: true,
                detected_models: vec![],
                default_model: None,
                default_thinking_level: None,
                thinking_levels: vec![],
                model_thinking_levels: Default::default(),
                supports_images: false,
                supports_steer: false,
                brand: None,
                ..RunnerInfo::default()
            }
        }

        fn terminal_handoff_command(&self, _external_session_id: &str) -> Option<String> {
            None
        }

        fn run(
            &self,
            request: RunnerRequest,
            _cancellation: &CancellationToken,
            _emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
        ) -> Result<RunnerOutcome, RunnerError> {
            *self.captured.lock().unwrap() = Some(request);
            Ok(RunnerOutcome::Completed {
                summary: "ok".into(),
                changed_files: vec![],
            })
        }
    }

    #[tokio::test]
    async fn runner_mcp_handle_injects_config_and_cleans_up() {
        let runtime =
            Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let captured = Arc::new(Mutex::new(None));
        let runner = Arc::new(CapturingRunner {
            captured: captured.clone(),
        });
        runtime.register_available_runner(runner.clone(), runner.detect());

        let workspace_dir = tempfile::tempdir().unwrap();
        let workspace = runtime
            .add_workspace(workspace_dir.path(), AccessMode::ReadOnly)
            .unwrap();
        let session = runtime
            .create_session(
                &workspace.id,
                "capture",
                SessionOrigin::Local,
                "测试 MCP 透传",
                None,
                None,
            )
            .unwrap();

        let handle = RunnerMcpHandle::start(runtime.clone()).await.unwrap();
        let config_path = handle.config_path().to_path_buf();
        assert!(config_path.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&config_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&config_path).unwrap()).unwrap();
        let url = parsed["mcpServers"]["tether"]["url"].as_str().unwrap();
        let auth = parsed["mcpServers"]["tether"]["headers"]["Authorization"]
            .as_str()
            .unwrap();
        assert!(url.starts_with("http://127.0.0.1:") && url.ends_with("/mcp"));
        assert!(auth.starts_with("Bearer ") && auth.len() > 40);

        let rx = runtime.subscribe();
        runtime
            .send_prompt(&session.id, "user", "hi")
            .unwrap();
        while let Ok(event) = rx.recv_timeout(std::time::Duration::from_secs(3)) {
            if let tether_core::RuntimeEvent::SessionEventAppended(ev) = event {
                if matches!(ev.kind, tether_core::SessionEventKind::Completed { .. }) {
                    break;
                }
            }
        }

        let req = captured.lock().unwrap().clone().expect("runner should run");
        assert_eq!(
            req.env.get(RUNNER_MCP_CONFIG_ENV).map(String::as_str),
            Some(config_path.to_str().unwrap())
        );

        handle.shutdown().await;
        assert!(!config_path.exists());

        // 关闭后新轮次不再注入已清理的配置文件路径。
        *captured.lock().unwrap() = None;
        runtime
            .send_prompt(&session.id, "user", "hi again")
            .unwrap();
        while let Ok(event) = rx.recv_timeout(std::time::Duration::from_secs(3)) {
            if let tether_core::RuntimeEvent::SessionEventAppended(ev) = event {
                if matches!(ev.kind, tether_core::SessionEventKind::Completed { .. }) {
                    break;
                }
            }
        }
        let req2 = captured.lock().unwrap().clone().expect("runner should run");
        assert!(!req2.env.contains_key(RUNNER_MCP_CONFIG_ENV));
    }
}
