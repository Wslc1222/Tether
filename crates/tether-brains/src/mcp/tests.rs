use super::*;
use crate::{
    BrainAdapter, BrainConfigValue, BrainConnectionState, BrainManager, GrokBrainAdapter,
    MemorySecretStore, SecretStore,
};
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};
use tether_core::{
    AccessMode, AgentRunner, ImageAttachment, RunnerError, RunnerEvent, RunnerInfo, RunnerOutcome,
    RunnerRequest, SqliteStore, Workspace,
};
use tokio::sync::mpsc as async_mpsc;

const WAIT: Duration = Duration::from_secs(5);
const VERSION: &str = "2025-11-25";

fn test_session(id: &str, workspace_id: &str) -> Session {
    Session {
        id: id.into(),
        title: "测试会话".into(),
        workspace_id: workspace_id.into(),
        runner_id: "synthetic".into(),
        has_brain_prompt: false,
        origin: SessionOrigin::Local,
        status: SessionStatus::Idle,
        external_session_id: None,
        model: None,
        thinking_level: None,
        unread: false,
        created_at_ms: 1,
        updated_at_ms: 2,
    }
}

#[test]
fn session_list_filters_only_for_nonempty_workspace_ids() {
    let sessions = vec![
        test_session("newest", "primary"),
        test_session("other", "secondary"),
        test_session("older", "primary"),
    ];
    for (args, expected) in [
        (json!({}), vec!["newest", "other", "older"]),
        (
            json!({ "workspace_id": " \t" }),
            vec!["newest", "other", "older"],
        ),
        (
            json!({ "workspace_id": "primary" }),
            vec!["newest", "older"],
        ),
        (json!({ "workspace_id": " secondary " }), vec![]),
        (json!({ "workspace_id": "unknown" }), vec![]),
    ] {
        let args: ListSessions = serde_json::from_value(args).unwrap();
        let result = session_list(sessions.clone(), args.workspace_id.as_deref());
        let ids: Vec<_> = result["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|session| session["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, expected);
    }
}

#[test]
fn session_history_groups_events_and_keeps_each_turn_status() {
    use SessionEventKind::*;

    let mut session = test_session("session", "primary");
    session.status = SessionStatus::Running;
    let events = [
        (
            Some("first"),
            Prompt {
                sender: "云端".into(),
                text: "首轮".into(),
                images: vec![ImageAttachment {
                    path: "/tmp/test/screenshot.png".into(),
                    mime_type: "image/png".into(),
                    name: None,
                }],
            },
        ),
        (
            Some("first"),
            ThoughtDelta {
                text: "检查".into(),
            },
        ),
        (
            Some("first"),
            ThoughtDelta {
                text: "项目".into(),
            },
        ),
        (
            Some("first"),
            ToolCall {
                tool_name: "read".into(),
                summary: "README.md".into(),
                ok: Some(true),
            },
        ),
        (
            Some("first"),
            Prompt {
                sender: "你".into(),
                text: "同时核对说明".into(),
                images: vec![],
            },
        ),
        (
            Some("first"),
            AssistantDelta {
                text: "读完".into(),
            },
        ),
        (Some("first"), AssistantDelta { text: "了".into() }),
        (
            Some("first"),
            Completed {
                summary: "读取完成".into(),
                changed_files: vec!["notes.md".into()],
            },
        ),
        (
            Some("second"),
            Failed {
                message: "合成错误".into(),
            },
        ),
        (
            None,
            Prompt {
                sender: "本地".into(),
                text: "取消这轮".into(),
                images: vec![],
            },
        ),
        (None, Cancelled),
        (
            None,
            Prompt {
                sender: "本地".into(),
                text: "继续".into(),
                images: vec![],
            },
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (request_id, kind))| SessionEvent {
        id: index.to_string(),
        session_id: session.id.clone(),
        request_id: request_id.map(str::to_owned),
        timestamp_ms: 2,
        kind,
    })
    .collect::<Vec<_>>();

    let history = session_history(&session, events.clone(), None);
    assert_eq!(history["total_turns"], 4);
    assert_eq!(history["returned_turns"], 4);
    assert_eq!(history["has_more"], false);
    assert_eq!(
        history["turns"][0],
        json!({
            "request_id": "first",
            "sender": "云端",
            "prompt": "首轮",
            "images": [{"name": "screenshot.png", "mime_type": "image/png"}],
            "steers": [{"sender": "你", "prompt": "同时核对说明", "images": []}],
            "status": "completed",
            "thinking_summary": "检查项目",
            "assistant_output": "读完了",
            "tool_calls": [{"tool_name": "read", "summary": "README.md", "ok": true}],
            "summary": "读取完成",
            "changed_files": ["notes.md"],
            "error": null,
        })
    );
    assert_eq!(history["turns"][1]["request_id"], "second");
    assert_eq!(history["turns"][1]["prompt"], Value::Null);
    assert_eq!(history["turns"][1]["status"], "failed");
    assert_eq!(history["turns"][1]["error"], "合成错误");
    assert_eq!(history["turns"][2]["status"], "cancelled");
    assert_eq!(history["turns"][3]["status"], "running");
    assert_eq!(history["turns"][3]["prompt"], "继续");

    session.status = SessionStatus::Cancelled;
    let recovered = session_history(&session, events, Some(1));
    assert_eq!(recovered["turns"][0]["status"], "cancelled");
}

#[test]
fn session_history_returns_recent_turns_in_order_with_bounded_limit() {
    let session = test_session("session", "primary");
    let empty = session_history(&session, vec![], None);
    assert_eq!(empty["turns"], json!([]));
    assert_eq!(empty["total_turns"], 0);
    assert_eq!(empty["returned_turns"], 0);
    assert_eq!(empty["has_more"], false);

    let events = (1..=52)
        .map(|index| SessionEvent {
            id: index.to_string(),
            session_id: session.id.clone(),
            request_id: Some(index.to_string()),
            timestamp_ms: index,
            kind: SessionEventKind::Cancelled,
        })
        .collect::<Vec<_>>();
    for (limit, returned) in [(None, 10), (Some(0), 1), (Some(2), 2), (Some(99), 50)] {
        let history = session_history(&session, events.clone(), limit);
        assert_eq!(history["total_turns"], 52);
        assert_eq!(history["returned_turns"], returned);
        assert_eq!(history["has_more"], true);
        let ids: Vec<_> = history["turns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|turn| turn["request_id"].as_str().unwrap())
            .collect();
        let expected: Vec<_> = (53 - returned..=52)
            .map(|index| index.to_string())
            .collect();
        assert_eq!(ids, expected);
    }
}

pub(crate) struct TestClient {
    http: Client,
    endpoint: String,
    bearer: Option<String>,
    session: Option<String>,
    next_id: AtomicU64,
}

impl TestClient {
    pub(crate) fn new(endpoint: String, bearer: Option<&str>) -> Self {
        Self {
            http: Client::builder().no_proxy().timeout(WAIT).build().unwrap(),
            endpoint,
            bearer: bearer.map(str::to_owned),
            session: None,
            next_id: AtomicU64::new(1),
        }
    }

    fn request(&self, method: Method) -> RequestBuilder {
        let mut request = self
            .http
            .request(method, &self.endpoint)
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header("MCP-Protocol-Version", VERSION);
        if let Some(bearer) = &self.bearer {
            request = request.bearer_auth(bearer);
        }
        if let Some(session) = &self.session {
            request = request.header("Mcp-Session-Id", session);
        }
        request
    }

    fn initialization(&self) -> RequestBuilder {
        self.request(Method::POST).json(&json!({
            "jsonrpc": "2.0",
            "id": self.next_id.fetch_add(1, Ordering::Relaxed),
            "method": "initialize",
            "params": {
                "protocolVersion": VERSION,
                "capabilities": {},
                "clientInfo": {"name": "tether-test", "version": "1"},
            }
        }))
    }

    pub(crate) async fn initialize(&mut self) {
        let response = self.initialization().send().await.unwrap();
        self.session = Some(
            response
                .headers()
                .get("mcp-session-id")
                .unwrap()
                .to_str()
                .unwrap()
                .into(),
        );
        let initialized = rpc_result(response).await;
        assert_eq!(initialized["protocolVersion"], VERSION);
        assert_eq!(initialized["serverInfo"]["name"], "tether");
        let response = self
            .request(Method::POST)
            .json(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
    }

    async fn rpc(&self, method: &str, params: Value) -> Value {
        rpc_result(
            self.request(Method::POST)
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": self.next_id.fetch_add(1, Ordering::Relaxed),
                    "method": method,
                    "params": params
                }))
                .send()
                .await
                .unwrap(),
        )
        .await
    }

    pub(crate) async fn call(&self, name: &str, arguments: Value) -> Value {
        let result = self
            .rpc(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
            .await;
        assert_ne!(result["isError"], true, "{result}");
        result["structuredContent"].clone()
    }
}

async fn rpc_result(response: reqwest::Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().await.unwrap();
    let message = if body.trim_start().starts_with('{') {
        serde_json::from_str::<Value>(&body).unwrap()
    } else {
        body.lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
            .find(|value| value.get("id").is_some())
            .unwrap_or_else(|| panic!("缺少 JSON-RPC 响应: {body}"))
    };
    assert!(message.get("error").is_none(), "{message}");
    message["result"].clone()
}

async fn terminal_notification(response: &mut reqwest::Response) -> Value {
    let mut buffer = Vec::new();
    while let Some(chunk) = response.chunk().await.unwrap() {
        buffer.extend_from_slice(&chunk);
        while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
            let line: Vec<_> = buffer.drain(..=end).collect();
            let Some(payload) = line.strip_prefix(b"data:") else {
                continue;
            };
            if let Ok(value) = serde_json::from_slice::<Value>(payload) {
                if value["method"] == "notifications/message"
                    && value["params"]["logger"] == "tether.request"
                {
                    return value["params"]["data"].clone();
                }
            }
        }
    }
    panic!("会话 SSE 流没有终态通知")
}

struct MockRunner {
    id: &'static str,
    started: async_mpsc::UnboundedSender<MockCall>,
}

struct MockCall {
    request: RunnerRequest,
    finish: mpsc::Sender<bool>,
}

impl AgentRunner for MockRunner {
    fn id(&self) -> &'static str {
        self.id
    }

    fn detect(&self) -> RunnerInfo {
        RunnerInfo {
            id: self.id().into(),
            display_name: self.id().into(),
            binary_path: None,
            available: true,
            detected_models: vec!["mock-model".into(), "fixed-model".into()],
            thinking_levels: vec!["high".into()],
            default_model: Some("mock-model".into()),
            default_thinking_level: Some("high".into()),
            model_thinking_levels: [("fixed-model".into(), Vec::new())].into(),
            supports_images: false,
            supports_steer: false,
            brand: None,
        }
    }

    fn run(
        &self,
        request: RunnerRequest,
        cancel: &tether_core::CancellationToken,
        emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        emit(RunnerEvent::ExternalSessionId(format!(
            "native-{}",
            request.session_id
        )))?;
        for kind in [
            SessionEventKind::ThoughtDelta {
                text: "检查".into(),
            },
            SessionEventKind::ThoughtDelta {
                text: "项目".into(),
            },
            SessionEventKind::ToolCall {
                tool_name: "read".into(),
                summary: "README.md".into(),
                ok: Some(true),
            },
            SessionEventKind::AssistantDelta {
                text: request.prompt.clone(),
            },
            SessionEventKind::AssistantDelta {
                text: "完成".into(),
            },
        ] {
            emit(RunnerEvent::Progress(kind))?;
        }
        let (finish, finished) = mpsc::channel();
        self.started.send(MockCall { request, finish }).unwrap();
        while !cancel.is_cancelled() {
            match finished.recv_timeout(Duration::from_millis(10)) {
                Ok(true) => {
                    return Ok(RunnerOutcome::Completed {
                        summary: "合成任务完成".into(),
                        changed_files: vec!["README.md".into()],
                    })
                }
                Ok(false) => return Err(RunnerError::Runtime("合成失败".into())),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(RunnerOutcome::Cancelled)
    }

    fn terminal_handoff_command(&self, _: &str) -> Option<String> {
        None
    }
}

#[tokio::test]
async fn start_session_prefills_defaults_only_when_compatible_with_the_selected_model() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let events = runtime.subscribe();
    let (started, mut calls) = async_mpsc::unbounded_channel();
    runtime.register_runner(Arc::new(MockRunner {
        id: "synthetic",
        started,
    }));
    let handler = TetherMcp {
        state: Arc::new(McpState {
            runtime: runtime.clone(),
            brain_id: "synthetic-brain".into(),
            notifications: McpNotifications::default(),
            recent: Mutex::default(),
        }),
        tool_router: TetherMcp::tool_router(),
        notification_task: OnceLock::new(),
        notify_info: Arc::new(AtomicBool::new(false)),
    };
    for (requested_model, requested_level, expected_model, expected_level) in [
        (None, None, "mock-model", Some("high")),
        (Some("fixed-model"), None, "fixed-model", None),
        (None, Some("low"), "mock-model", Some("low")),
    ] {
        let result = handler
            .start_session(Parameters(StartSession {
                workspace_id: workspace.id.clone(),
                runner_id: None,
                prompt: "开始".into(),
                title: None,
                model: requested_model.map(str::to_owned),
                thinking_level: requested_level.map(str::to_owned),
            }))
            .await
            .unwrap();
        let accepted = result.structured_content.unwrap();
        let session_id = accepted["session_id"].as_str().unwrap();
        let call = tokio::time::timeout(WAIT, calls.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(call.request.session_id, session_id);
        assert_eq!(call.request.model.as_deref(), Some(expected_model));
        assert_eq!(call.request.thinking_level.as_deref(), expected_level);
        assert!(events.try_iter().any(
            |event| matches!(event, RuntimeEvent::SessionUpserted(session)
            if session.id == session_id && session.status == SessionStatus::Idle
                && session.model.as_deref() == Some(expected_model)
                && session.thinking_level.as_deref() == expected_level)
        ));
        call.finish.send(true).unwrap();
    }
}

#[tokio::test]
async fn streamable_http_runs_a_brain_session_and_local_user_resumes_it() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = Workspace {
        id: "allowed".into(),
        name: "授权项目".into(),
        path: directory.path().canonicalize().unwrap(),
        access_mode: AccessMode::ReadOnly,
        default_runner: Some("preferred".into()),
    };
    let store = SqliteStore::open_in_memory().unwrap();
    store.create_workspace(&workspace).unwrap();
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    let events = runtime.subscribe();
    let (started, mut calls) = async_mpsc::unbounded_channel();
    for id in ["first", "preferred"] {
        runtime.register_runner(Arc::new(MockRunner {
            id,
            started: started.clone(),
        }));
    }
    let (push, mut pushed) = async_mpsc::unbounded_channel();
    let mut options = McpServerOptions::new("dot", 0);
    let notifications = options.notifications.clone();
    options.on_event = Some(Arc::new(move |event| {
        push.send(event.clone()).unwrap();
        notifications.publish(event);
        Ok(())
    }));
    let server = McpServer::start(runtime.clone(), options).await.unwrap();
    assert!(server.local_addr().ip().is_loopback());
    let mut client = TestClient::new(server.endpoint(), None);
    client.initialize().await;
    client
        .rpc("logging/setLevel", json!({"level": "info"}))
        .await;
    let mut notifications = client.request(Method::GET).send().await.unwrap();
    assert_eq!(notifications.status(), StatusCode::OK);

    let tools = client.rpc("tools/list", json!({})).await;
    let names: std::collections::BTreeSet<_> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "list_workspaces",
            "list_runners",
            "list_sessions",
            "start_session",
            "send_message",
            "get_request_result",
            "get_session_history",
            "cancel_request",
        ]
        .into()
    );
    let workspaces = client.call("list_workspaces", json!({})).await;
    assert_eq!(workspaces["workspaces"], json!([workspace]));
    let runners = client.call("list_runners", json!({})).await;
    assert_eq!(
        runners["runners"][1]["detected_models"],
        json!(["mock-model", "fixed-model"])
    );
    let accepted = client
        .call(
            "start_session",
            json!({
                "workspace_id": workspace.id,
                "prompt": "首轮",
                "model": "mock-model",
                "thinking_level": "high",
            }),
        )
        .await;
    let session_id = accepted["session_id"].as_str().unwrap();
    let request_id = accepted["request_id"].as_str().unwrap();
    assert_eq!(accepted["status"], "running");

    let expected_origin = SessionOrigin::Brain {
        brain_id: "dot".into(),
    };
    assert!(events.try_iter().any(|event| matches!(event, RuntimeEvent::SessionUpserted(session)
        if session.id == session_id && session.origin == expected_origin && session.status == SessionStatus::Running)));
    let first = tokio::time::timeout(WAIT, calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.request.request_id, request_id);
    assert_eq!(first.request.access_mode, AccessMode::ReadOnly);
    assert_eq!(first.request.model.as_deref(), Some("mock-model"));
    assert_eq!(first.request.thinking_level.as_deref(), Some("high"));
    assert!(first.request.external_session_id.is_none());

    let other_directory = tempfile::tempdir().unwrap();
    let other_workspace = runtime
        .add_workspace(other_directory.path(), AccessMode::ReadOnly)
        .unwrap();
    runtime
        .create_session(
            &other_workspace.id,
            "first",
            SessionOrigin::Local,
            "其他工作区会话",
            None,
            None,
        )
        .unwrap();
    let sessions = client.call("list_sessions", json!({})).await;
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 2);
    let without_arguments = client
        .rpc("tools/call", json!({ "name": "list_sessions" }))
        .await;
    assert_eq!(without_arguments["structuredContent"], sessions);
    let filtered = client
        .call("list_sessions", json!({ "workspace_id": workspace.id }))
        .await;
    assert_eq!(filtered["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["sessions"][0]["id"], session_id);
    assert_eq!(filtered["sessions"][0]["origin"], json!(expected_origin));
    assert_eq!(filtered["sessions"][0]["runner_id"], "preferred");
    let partial = client
        .call("get_request_result", json!({ "session_id": session_id }))
        .await;
    assert_eq!(partial["status"], "running");
    assert_eq!(partial["sender"], "dot");
    assert_eq!(partial["prompt"], "首轮");
    assert_eq!(partial["image_count"], 0);
    assert_eq!(partial["thinking_summary"], "检查项目");
    assert_eq!(partial["assistant_output"], "首轮完成");
    assert_eq!(
        partial["tool_calls"][0],
        json!({"tool_name": "read", "summary": "README.md", "ok": true})
    );
    first.finish.send(true).unwrap();
    let event = tokio::time::timeout(WAIT, pushed.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.request_id.as_deref(), Some(request_id));
    assert!(matches!(event.kind, SessionEventKind::Completed { .. }));
    assert_eq!(
        terminal_notification(&mut notifications).await,
        json!({
            "session_id": session_id, "request_id": request_id, "status": "completed"
        })
    );
    let result = client
        .call(
            "get_request_result",
            json!({ "session_id": session_id, "request_id": request_id }),
        )
        .await;
    assert_eq!(result["summary"], "合成任务完成");
    assert_eq!(result["changed_files"], json!(["README.md"]));

    let local_id = runtime.send_prompt(session_id, "本地", "本地接管").unwrap();
    let resumed = tokio::time::timeout(WAIT, calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resumed.request.session_id, session_id);
    assert_eq!(resumed.request.request_id, local_id);
    assert_eq!(
        resumed.request.external_session_id,
        Some(format!("native-{session_id}"))
    );
    resumed.finish.send(true).unwrap();
    let event = tokio::time::timeout(WAIT, pushed.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.request_id, Some(local_id.clone()));
    let result = client
        .call("get_request_result", json!({ "session_id": session_id }))
        .await;
    assert_eq!(result["request_id"], local_id);
    assert_eq!(result["assistant_output"], "本地接管完成");
    let previous = client
        .call(
            "get_request_result",
            json!({ "session_id": session_id, "request_id": request_id }),
        )
        .await;
    assert_eq!(previous["assistant_output"], "首轮完成");

    let history = client
        .call("get_session_history", json!({ "session_id": session_id }))
        .await;
    let session = runtime.get_session(session_id).unwrap().unwrap();
    assert_eq!(
        history["session"],
        json!({
            "id": session_id,
            "title": "首轮",
            "workspace_id": workspace.id,
            "runner_id": "preferred",
            "origin": expected_origin,
            "status": "completed",
            "updated_at_ms": session.updated_at_ms,
        })
    );
    assert_eq!(history["total_turns"], 2);
    assert_eq!(history["returned_turns"], 2);
    assert_eq!(history["has_more"], false);
    assert_eq!(history["turns"][0]["request_id"], request_id);
    assert_eq!(history["turns"][0]["sender"], "dot");
    assert_eq!(history["turns"][1]["request_id"], local_id);
    assert_eq!(history["turns"][1]["sender"], "本地");
    assert_eq!(history["turns"][1]["prompt"], "本地接管");
    let recent = client
        .call(
            "get_session_history",
            json!({ "session_id": session_id, "limit": 1 }),
        )
        .await;
    assert_eq!(recent["total_turns"], 2);
    assert_eq!(recent["returned_turns"], 1);
    assert_eq!(recent["has_more"], true);
    assert_eq!(recent["turns"], json!([history["turns"][1]]));

    let local = runtime
        .create_session(
            &workspace.id,
            "first",
            SessionOrigin::Local,
            "本地会话",
            None,
            None,
        )
        .unwrap();
    let accepted = client
        .call(
            "send_message",
            json!({"session_id": local.id, "prompt": "模拟错误"}),
        )
        .await;
    assert_eq!(accepted["status"], "running");
    let call = tokio::time::timeout(WAIT, calls.recv())
        .await
        .unwrap()
        .unwrap();
    call.finish.send(false).unwrap();
    let event = tokio::time::timeout(WAIT, pushed.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.session_id, local.id);
    assert!(matches!(event.kind, SessionEventKind::Failed { .. }));
    let result = client
        .call("get_request_result", json!({ "session_id": local.id }))
        .await;
    assert_eq!(result["status"], "failed");
    assert!(result["error"].as_str().unwrap().contains("合成失败"));

    for by_session in [false, true] {
        let accepted = client
            .call(
                "send_message",
                json!({"session_id": local.id, "prompt": "取消此轮"}),
            )
            .await;
        let call = tokio::time::timeout(WAIT, calls.recv())
            .await
            .unwrap()
            .unwrap();
        let args = if by_session {
            json!({"session_id": local.id})
        } else {
            json!({"request_id": accepted["request_id"]})
        };
        assert_eq!(client.call("cancel_request", args).await["cancelled"], true);
        let event = tokio::time::timeout(WAIT, pushed.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(event.kind, SessionEventKind::Cancelled));
        drop(call);
    }
    assert_eq!(
        client
            .call("get_request_result", json!({"session_id": local.id}))
            .await["status"],
        "cancelled"
    );
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn requires_bearer_and_only_observes_accepted_requests() {
    const TOKEN: &str = "synthetic-token";
    let secrets = MemorySecretStore::default();
    secrets.set("test.bearer_token", TOKEN).unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let seen = Arc::new(AtomicU64::new(0));
    let observe = seen.clone();
    let mut options = McpServerOptions::new("test", 0);
    options.bearer_token = secrets.get("test.bearer_token").unwrap();
    options.on_request = Some(Arc::new(move || {
        observe.fetch_add(1, Ordering::Relaxed);
    }));
    let server = McpServer::start(runtime, options).await.unwrap();
    for bearer in [None, Some("wrong-token")] {
        let response = TestClient::new(server.endpoint(), bearer)
            .initialization()
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
    }
    let mut client = TestClient::new(server.endpoint(), Some(TOKEN));
    let invalid_origin = client
        .initialization()
        .header(header::ORIGIN, "https://invalid.example")
        .send()
        .await
        .unwrap();
    assert_eq!(invalid_origin.status(), StatusCode::FORBIDDEN);
    assert_eq!(seen.load(Ordering::Relaxed), 0);
    client.initialize().await;
    assert_eq!(
        client.call("list_workspaces", json!({})).await,
        json!({"workspaces": []})
    );
    assert!(seen.load(Ordering::Relaxed) >= 3);
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn grok_requires_bearer_and_creates_a_shared_session_over_loopback() {
    const TOKEN: &str = "synthetic-grok-bearer";
    let directory = tempfile::tempdir().unwrap();
    let config_path = directory.path().join("brains.json");
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let (started, mut calls) = async_mpsc::unbounded_channel();
    runtime.register_runner(Arc::new(MockRunner {
        id: "synthetic",
        started,
    }));
    let events = runtime.subscribe();
    let adapter: Arc<dyn BrainAdapter> = Arc::new(GrokBrainAdapter::new(runtime.clone()));
    let secrets = Arc::new(MemorySecretStore::default());
    let manager = BrainManager::open(&config_path, secrets.clone(), [adapter]).unwrap();
    let mut status = manager.subscribe_status("grok").unwrap();

    assert!(
        matches!(manager.connect("grok").await, Err(BrainError::InvalidConfig(message)) if message.contains("Bearer Token"))
    );
    assert_eq!(status.borrow().state, BrainConnectionState::Disconnected);
    manager
        .set_config_value(
            "grok",
            "bearer_token",
            Some(BrainConfigValue::Text(TOKEN.into())),
        )
        .unwrap();
    manager
        .set_config_value(
            "grok",
            "public_base_url",
            Some(BrainConfigValue::Text(
                "https://grok.example.test/proxy/".into(),
            )),
        )
        .unwrap();
    assert!(!std::fs::read_to_string(config_path)
        .unwrap()
        .contains(TOKEN));
    assert_eq!(
        secrets.get("grok.bearer_token").unwrap().as_deref(),
        Some(TOKEN)
    );

    manager.connect("grok").await.unwrap();
    let ready = status.borrow().clone();
    assert_eq!(ready.state, BrainConnectionState::LocalReady);
    let detail = ready.detail.unwrap();
    assert!(!detail.contains(TOKEN));
    let (local, public) = detail
        .strip_prefix("本地 MCP 已监听 ")
        .unwrap()
        .split_once(" · 公网 MCP ")
        .unwrap();
    assert!(local.starts_with("http://127.0.0.1:") && local.ends_with("/mcp"));
    assert_eq!(public, "https://grok.example.test/proxy/mcp");

    for bearer in [None, Some("wrong-grok-bearer")] {
        let response = TestClient::new(local.into(), bearer)
            .initialization()
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
    }
    assert_eq!(status.borrow().state, BrainConnectionState::LocalReady);
    let mut client = TestClient::new(local.into(), Some(TOKEN));
    client.initialize().await;
    let accepted = client.call("start_session", json!({"workspace_id": workspace.id, "runner_id": "synthetic", "prompt": "Grok 合成指令"})).await;
    let session_id = accepted["session_id"].as_str().unwrap();
    let origin = SessionOrigin::Brain {
        brain_id: "grok".into(),
    };
    assert_eq!(accepted["status"], "running");
    assert!(events.try_iter().any(|event| matches!(event, RuntimeEvent::SessionUpserted(session)
        if session.id == session_id && session.origin == origin && session.status == SessionStatus::Running)));
    assert_eq!(
        runtime.get_session(session_id).unwrap().unwrap().origin,
        origin
    );

    let call = tokio::time::timeout(WAIT, calls.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(call.request.prompt, "Grok 合成指令");
    call.finish.send(true).unwrap();
    let connected = tokio::time::timeout(
        WAIT,
        status.wait_for(|status| status.state == BrainConnectionState::Connected),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    assert_eq!(connected.detail.as_deref(), Some(detail.as_str()));

    manager.disconnect("grok").await.unwrap();
    assert_eq!(status.borrow().state, BrainConnectionState::Disconnected);
    assert!(client
        .initialization()
        .send()
        .await
        .unwrap_err()
        .is_connect());
}
