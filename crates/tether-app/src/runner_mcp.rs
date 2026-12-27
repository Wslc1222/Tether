use std::{
    collections::{BTreeMap, HashMap},
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

use serde_json::json;
use tether_bots::mcp::{BearerValidator, McpServer, McpServerOptions, SubscriptionPrincipal};
use tether_core::{bot_tools::ToolTarget, TetherRuntime};
use uuid::Uuid;

pub(crate) const RUNNER_MCP_CONFIG_ENV: &str = "TETHER_MCP_CONFIG";

struct Credential {
    token: String,
    config_path: PathBuf,
}

// 随机前缀只用于索引，密钥部分不参与哈希表比较。凭据识别会话并隔离 Runner
// 端点权限，不提供同一 macOS UID 下进程间的系统级强隔离。
#[derive(Default)]
struct Registry {
    sessions: HashMap<String, Credential>,
    by_prefix: HashMap<String, String>,
}

impl Registry {
    fn validate(&self, token: &str) -> Option<SubscriptionPrincipal> {
        let (prefix, _) = token.split_once('.')?;
        let session_id = self.by_prefix.get(prefix)?;
        let credential = self.sessions.get(session_id)?;
        BearerValidator::token_matches(token, &credential.token).then(|| SubscriptionPrincipal {
            bot_id: session_id.clone(),
            principal_id: session_id.clone(),
        })
    }

    fn config(&mut self, dir: &Path, endpoint: &str, session_id: &str) -> Result<PathBuf, String> {
        if let Some(existing) = self.sessions.get(session_id) {
            return Ok(existing.config_path.clone());
        }
        let prefix = Uuid::new_v4().simple().to_string();
        let token = format!(
            "{prefix}.{}{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        let config_path = dir.join(format!("{prefix}.json"));
        write_mcp_config(&config_path, endpoint, &token)?;
        self.by_prefix.insert(prefix, session_id.into());
        self.sessions.insert(
            session_id.into(),
            Credential {
                token,
                config_path: config_path.clone(),
            },
        );
        Ok(config_path)
    }
}

pub(crate) struct RunnerMcpHandle {
    server: Option<McpServer>,
    dir: PathBuf,
    registry: Arc<RwLock<Registry>>,
    runtime: Arc<TetherRuntime>,
}

impl RunnerMcpHandle {
    pub(crate) async fn start(runtime: Arc<TetherRuntime>) -> Result<Self, String> {
        let registry = Arc::new(RwLock::new(Registry::default()));
        let auth = registry.clone();
        let mut options = McpServerOptions::for_target("local-runner", 0, ToolTarget::Runners);
        options.bearer_validator = Some(BearerValidator {
            validate: Arc::new(move |token| auth.read().unwrap().validate(token)),
            challenge: "Bearer".parse().unwrap(),
        });
        let server = McpServer::start(runtime.clone(), options)
            .await
            .map_err(|error| error.to_string())?;
        let dir = env::temp_dir().join(format!(
            "tether-runner-mcp-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        builder
            .create(&dir)
            .map_err(|error| format!("创建 Runner MCP 目录失败：{error}"))?;

        let revocations = registry.clone();
        runtime.set_runner_session_revoker(Some(Arc::new(move |session_id| {
            let mut registry = revocations.write().unwrap();
            let Some(credential) = registry.sessions.remove(session_id) else {
                return;
            };
            let (prefix, _) = credential.token.split_once('.').unwrap();
            registry.by_prefix.remove(prefix);
            drop(registry);
            if let Err(error) = fs::remove_file(credential.config_path) {
                eprintln!("删除 Runner MCP 配置失败：{error}");
            }
        })));

        let endpoint = server.endpoint();
        let credentials = registry.clone();
        let directory = dir.clone();
        runtime.set_runner_env_provider(Some(Arc::new(move |session_id| {
            let path = credentials
                .write()
                .unwrap()
                .config(&directory, &endpoint, session_id)?;
            Ok(BTreeMap::from([(
                RUNNER_MCP_CONFIG_ENV.into(),
                path.to_string_lossy().into_owned(),
            )]))
        })));
        Ok(Self {
            server: Some(server),
            dir,
            registry,
            runtime,
        })
    }

    pub(crate) async fn shutdown(mut self) {
        let server = self.server.take();
        drop(self);
        if let Some(server) = server {
            let _ = server.shutdown().await;
        }
    }
}

impl Drop for RunnerMcpHandle {
    fn drop(&mut self) {
        self.runtime.set_runner_env_provider(None);
        self.runtime.set_runner_session_revoker(None);
        let mut registry = self.registry.write().unwrap();
        *registry = Registry::default();
        if let Err(error) = fs::remove_dir_all(&self.dir) {
            eprintln!("清理 Runner MCP 目录失败：{error}");
        }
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
    use std::{sync::mpsc, time::Duration};
    use tether_core::{
        AccessMode, AgentRunner, CancellationToken, RunnerError, RunnerEvent, RunnerInfo,
        RunnerOutcome, RunnerRequest, SessionOrigin, SqliteStore,
    };

    struct CapturingRunner {
        captured: mpsc::Sender<RunnerRequest>,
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
            self.captured.send(request).unwrap();
            Ok(RunnerOutcome::Completed {
                summary: "ok".into(),
                changed_files: vec![],
            })
        }
    }

    #[tokio::test]
    async fn runner_mcp_handle_injects_config_and_cleans_up() {
        use tether_core::{RuntimeEvent, SessionEventKind};

        const WAIT: Duration = Duration::from_secs(5);
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let (captured, requests) = mpsc::channel();
        let runner = Arc::new(CapturingRunner { captured });
        runtime.register_available_runner(runner.clone(), runner.detect());
        let directory = tempfile::tempdir().unwrap();
        let workspace = runtime
            .add_workspace(directory.path(), AccessMode::ReadOnly)
            .unwrap();
        let handle = RunnerMcpHandle::start(runtime.clone()).await.unwrap();
        let create = |workspace_id: &str| {
            runtime
                .create_session(
                    workspace_id,
                    "capture",
                    SessionOrigin::Local,
                    "测试 MCP 透传",
                    None,
                    None,
                )
                .unwrap()
                .id
        };
        let (first, second) = (create(&workspace.id), create(&workspace.id));
        let events = runtime.subscribe();
        let completed = || loop {
            if let RuntimeEvent::SessionEventAppended(ev) = events.recv_timeout(WAIT).unwrap() {
                if matches!(ev.kind, SessionEventKind::Completed { .. }) {
                    break;
                }
            }
        };
        runtime.send_prompt(&first, "user", "hi").unwrap();
        runtime.send_prompt(&second, "user", "hi").unwrap();
        completed();
        completed();
        let paths: HashMap<_, _> = (0..2)
            .map(|_| {
                let request = requests.recv_timeout(WAIT).unwrap();
                (
                    request.session_id,
                    PathBuf::from(&request.env[RUNNER_MCP_CONFIG_ENV]),
                )
            })
            .collect();
        let dir = paths[&first].parent().unwrap();
        assert_eq!(paths[&second].parent(), Some(dir));
        assert_ne!(paths[&first], paths[&second]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            for path in paths.values() {
                assert_eq!(
                    fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        }
        let read = |path: &Path| {
            let parsed: serde_json::Value =
                serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            parsed["mcpServers"]["tether"].clone()
        };
        let a = read(&paths[&first]);
        let b = read(&paths[&second]);
        assert_eq!(a["url"], b["url"]);
        let url = a["url"].as_str().unwrap();
        assert!(url.starts_with("http://127.0.0.1:") && url.ends_with("/mcp"));
        let addr = url
            .strip_prefix("http://")
            .unwrap()
            .strip_suffix("/mcp")
            .unwrap();
        let auth_a = a["headers"]["Authorization"].as_str().unwrap();
        let auth_b = b["headers"]["Authorization"].as_str().unwrap();
        assert!(auth_a != auth_b && auth_a.starts_with("Bearer ") && auth_a.len() > 40);
        let status = async |auth: &str| {
            let addr = addr.to_owned();
            let request = format!(
                "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {auth}\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
            );
            tokio::task::spawn_blocking(move || {
                use std::io::{BufRead, BufReader};
                let mut stream = std::net::TcpStream::connect(addr).unwrap();
                stream.set_read_timeout(Some(WAIT)).unwrap();
                stream.write_all(request.as_bytes()).unwrap();
                BufReader::new(stream).lines().next().unwrap().unwrap()
            })
            .await
            .unwrap()
        };
        assert!(!status(auth_a).await.contains("401"));
        runtime.send_prompt(&second, "user", "again").unwrap();
        completed();
        assert_eq!(
            Path::new(&requests.recv_timeout(WAIT).unwrap().env[RUNNER_MCP_CONFIG_ENV]),
            paths[&second]
        );
        // 不启动 PluginWorker，不消费删除事件。返回时文件与注册表必须已同步清理。
        let assert_empty = || {
            let registry = handle.registry.read().unwrap();
            assert!(registry.sessions.is_empty() && registry.by_prefix.is_empty());
            assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
        };
        runtime.delete_session(&first).unwrap();
        assert!(!paths[&first].exists());
        assert!(status(auth_a).await.contains("401 Unauthorized"));
        assert!(!status(auth_b).await.contains("401"));
        runtime.delete_session(&second).unwrap();
        assert_empty();
        assert!(status(auth_b).await.contains("401 Unauthorized"));

        let mut workspace_auth = Vec::new();
        for _ in 0..2 {
            runtime
                .send_prompt(&create(&workspace.id), "user", "hi")
                .unwrap();
            completed();
            let req = requests.recv_timeout(WAIT).unwrap();
            let config = read(Path::new(&req.env[RUNNER_MCP_CONFIG_ENV]));
            workspace_auth.push(
                config["headers"]["Authorization"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
        }
        assert_eq!(handle.registry.read().unwrap().sessions.len(), 2);
        runtime.remove_workspace(&workspace.id).unwrap();
        assert_empty();
        for auth in workspace_auth {
            assert!(status(&auth).await.contains("401 Unauthorized"));
        }
        handle.shutdown().await;
        assert!(!dir.exists());
        let workspace = runtime
            .add_workspace(directory.path(), AccessMode::ReadOnly)
            .unwrap();
        runtime
            .send_prompt(&create(&workspace.id), "user", "hi again")
            .unwrap();
        completed();
        assert!(!requests
            .recv_timeout(WAIT)
            .unwrap()
            .env
            .contains_key(RUNNER_MCP_CONFIG_ENV));
    }

    #[tokio::test]
    async fn shutdown_revokes_registered_tokens_and_keeps_paths_inside_private_directory() {
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let handle = RunnerMcpHandle::start(runtime).await.unwrap();
        let registry = handle.registry.clone();
        let path = registry
            .write()
            .unwrap()
            .config(
                &handle.dir,
                &handle.server.as_ref().unwrap().endpoint(),
                "../session",
            )
            .unwrap();
        assert_eq!(path.parent(), Some(handle.dir.as_path()));
        let token = registry.read().unwrap().sessions["../session"]
            .token
            .clone();
        assert_eq!(
            registry.read().unwrap().validate(&token).unwrap().bot_id,
            "../session"
        );
        let mut forged = token.clone().into_bytes();
        *forged.last_mut().unwrap() ^= 1;
        assert!(registry
            .read()
            .unwrap()
            .validate(std::str::from_utf8(&forged).unwrap())
            .is_none());
        handle.shutdown().await;
        assert!(registry.read().unwrap().validate(&token).is_none());
        assert!(!path.exists());
    }
}
