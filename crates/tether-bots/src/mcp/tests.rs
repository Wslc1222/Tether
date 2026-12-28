use super::*;
use crate::{
    BotAdapter, BotConfigValue, BotConnectionState, BotManager, GrokBotAdapter, MemorySecretStore,
    SecretStore,
};
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use tether_core::{
    AccessMode, AgentRunner, ImageAttachment, RunnerError, RunnerEvent, RunnerInfo, RunnerOutcome,
    RunnerRequest, SqliteStore, Workspace,
};
use tokio::sync::mpsc as async_mpsc;

const WAIT: Duration = Duration::from_secs(5);
const VERSION: &str = "2025-11-25";

fn probe_plugin(runtime: Arc<TetherRuntime>) -> (tempfile::TempDir, tether_plugins::PluginHost) {
    use tether_plugins::{
        settings::{MemorySecretStore as PluginSecrets, PluginSettingsStore},
        PluginHost,
    };
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("probe");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        r#"
protocol_version = 3
id = "probe"
name = "回环测试"
version = "1"
entry = "python3 -u plugin.py"
slots = []
[mcp]
targets = ["bots"]
"#,
    )
    .unwrap();
    std::fs::write(dir.join("plugin.py"), r#"
import json, sys
from pathlib import Path
def send(**fields):
    print(json.dumps(fields), flush=True)
for line in sys.stdin:
    msg = json.loads(line)
    params = msg.get('params', {})
    if msg.get('event') == 'host.init':
        assert params['protocol_version'] == 3
        schema = {'type':'object','properties':{'mode':{'type':'string'}},'required':['mode']}
        tools = [
            dict(name='echo', description='测试', input_schema=schema, timeout_ms=1000, targets=['bots']),
            dict(name='local', description='测试', input_schema=schema, targets=['runners'],
                 annotations=dict(read_only_hint=False, open_world_hint=True)),
            dict(name='lookup', description='查询', input_schema=schema,
                 annotations=dict(read_only_hint=True, destructive_hint=False,
                                  idempotent_hint=True, open_world_hint=False)),
        ]
        resources = [dict(uri='probe://'+target, name=target, mime_type='text/plain', targets=[target])
                     for target in ['bots', 'runners']]
        send(id='tools', method='mcp.register_tools', params=dict(tools=tools))
        send(id='resources', method='mcp.register_resources', params=dict(resources=resources))
    elif msg.get('method') == 'mcp.call_tool':
        assert params['caller_target']==('runners' if params['tool_name']=='local' else 'bots')
        mode = params['arguments']['mode']
        if mode in ['timeout','restart']:
            Path(mode).touch()
            continue
        content = [dict(type='text', text=mode), dict(type='image', data='YQ==', mime_type='image/png'),
                   dict(type='resource', uri='probe://text', mime_type='text/plain', text=mode),
                   dict(type='resource', uri='probe://link')]
        send(id=msg['id'], ok=True, result=dict(content=content,
             structured_content=dict(caller=params['caller'], name=params['tool_name'])))
    elif msg.get('method') == 'mcp.read_resource':
        uri = params['uri']
        assert uri=='probe://'+params['caller_target']
        send(id=msg['id'], ok=True, result=dict(contents=[
            dict(uri=uri, mime_type='text/plain', text=params['caller']),
            dict(uri=uri, mime_type='application/octet-stream', blob='YQ==')]))
    elif msg.get('event') == 'mcp.cancel_tool':
        Path('cancelled').touch()
    elif msg.get('event') == 'host.shutdown':
        break
"#).unwrap();
    let host = PluginHost::discover_with_trusted_root(
        runtime.clone(),
        [root.path()],
        PluginSettingsStore::new(
            root.path().join("settings.json"),
            Arc::new(PluginSecrets::default()),
        ),
        Arc::new(tether_plugins::NoopHostBridge),
        Some(root.path().into()),
    );
    (root, host)
}

#[tokio::test]
async fn plugin_tools_follow_the_process_across_live_mcp_sessions() {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let (root, host) = probe_plugin(runtime.clone());
    let dir = root.path().join("probe");
    let mut options = McpServerOptions::new("synthetic-bot", 0);
    options.bearer_token = Some("test-credential".into());
    let server = McpServer::start(runtime.clone(), options).await.unwrap();
    let mut client = TestClient::new(server.endpoint(), Some("test-credential"));
    client.initialize().await;
    let notifications = client.request(Method::GET).send().await.unwrap();
    let modern = client
        .http
        .post(server.endpoint())
        .bearer_auth("test-credential")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("Mcp-Protocol-Version", "2026-07-28")
        .header("Mcp-Method", "subscriptions/listen")
        .json(
            &json!({"jsonrpc":"2.0","id":2,"method":"subscriptions/listen","params":{
                "notifications":{"toolsListChanged":true},
                "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28",
                    "io.modelcontextprotocol/clientInfo":{"name":"probe","version":"1"},
                    "io.modelcontextprotocol/clientCapabilities":{}}
            }}),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(modern.status(), StatusCode::OK);
    let mut changed = runtime.bot_tools.subscribe();
    host.start_plugin("probe").await.unwrap();
    tokio::time::timeout(WAIT, async {
        while runtime.bot_tools.get("probe.echo").is_none()
            || runtime
                .bot_tools
                .list_resources_for(ToolTarget::Runners)
                .is_empty()
        {
            changed.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    for mut stream in [notifications, modern] {
        tokio::time::timeout(WAIT, async {
            let mut body = Vec::new();
            while let Some(chunk) = stream.chunk().await.unwrap() {
                body.extend_from_slice(&chunk);
                if String::from_utf8_lossy(&body).contains("notifications/tools/list_changed") {
                    return;
                }
            }
            panic!("已连接的 Bot 没有收到工具变化通知");
        })
        .await
        .unwrap();
    }
    let list = client.rpc("tools/list", json!({})).await;
    let tools = list["tools"].as_array().unwrap();
    let echo = tools.iter().find(|t| t["name"] == "probe.echo").unwrap();
    assert_eq!(echo["inputSchema"]["required"], json!(["mode"]));
    assert!(echo.get("annotations").is_none());
    let lookup = tools.iter().find(|t| t["name"] == "probe.lookup").unwrap();
    assert_eq!(
        lookup["annotations"],
        json!({
            "readOnlyHint": true, "destructiveHint": false,
            "idempotentHint": true, "openWorldHint": false
        })
    );
    let call = |mode: &'static str| {
        client.rpc(
            "tools/call",
            json!({"name":"probe.echo","arguments":{"mode":mode}}),
        )
    };
    let invalid = client
        .rpc_envelope(
            "tools/call",
            json!({"name":"probe.echo","arguments":{"mode":123}}),
        )
        .await;
    assert_eq!(invalid["error"]["code"], -32602);
    let expired = call("timeout").await;
    assert_eq!(expired["isError"], true);
    assert_eq!(expired["content"][0]["text"], "插件调用超时");
    let wait_file = |name| {
        let path = dir.join(name);
        async move {
            tokio::time::timeout(WAIT, async {
                while !path.exists() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap()
        }
    };
    wait_file("cancelled").await;
    let (interrupted, ()) = tokio::join!(call("restart"), async {
        wait_file("restart").await;
        host.stop_plugin("probe").await.unwrap();
        host.start_plugin("probe").await.unwrap();
    });
    assert_eq!(interrupted["isError"], true);
    tokio::time::timeout(WAIT, async {
        while runtime.bot_tools.get("probe.echo").is_none() {
            changed.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(
        call("after-restart").await["content"][0]["text"],
        "after-restart"
    );
    for uninstall in [false, true] {
        tokio::time::timeout(WAIT, async {
            while runtime
                .bot_tools
                .get_resource_for(ToolTarget::Bots, "probe://bots")
                .is_none()
                || runtime.bot_tools.get("probe.echo").is_none()
            {
                changed.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        let mut stream = client.request(Method::GET).send().await.unwrap();
        if uninstall {
            host.uninstall_plugin("probe").await.unwrap();
        } else {
            host.set_plugin_enabled("probe", false).unwrap();
        }
        assert!(runtime
            .bot_tools
            .get_resource_for(ToolTarget::Bots, "probe://bots")
            .is_none());
        assert!(runtime.bot_tools.get("probe.echo").is_none());
        tokio::time::timeout(WAIT, async {
            let mut body = Vec::new();
            while let Some(chunk) = stream.chunk().await.unwrap() {
                body.extend_from_slice(&chunk);
                let text = String::from_utf8_lossy(&body);
                if text.contains("notifications/tools/list_changed")
                    && text.contains("notifications/resources/list_changed")
                {
                    return;
                }
            }
            panic!("未收到工具与资源目录变更通知");
        })
        .await
        .unwrap();
        let denied = client
            .rpc_envelope(
                "tools/call",
                json!({"name":"probe.echo","arguments":{"mode":"old"}}),
            )
            .await;
        assert!(
            denied["error"].is_object() || denied["result"]["isError"] == true,
            "{denied}"
        );
        if !uninstall {
            host.start_plugin("probe").await.unwrap();
        }
    }
    let list = client.rpc("tools/list", json!({})).await;
    assert!(!list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "probe.echo"));
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn plugin_content_resources_and_audit_respect_the_endpoint_target() {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let (_root, host) = probe_plugin(runtime.clone());
    let mut changed = runtime.bot_tools.subscribe();
    let mut audit = runtime.bot_tools.subscribe_audit();
    host.start_plugin("probe").await.unwrap();
    tokio::time::timeout(WAIT, async {
        while runtime.bot_tools.get("probe.echo").is_none()
            || runtime
                .bot_tools
                .list_resources_for(ToolTarget::Runners)
                .is_empty()
        {
            changed.changed().await.unwrap();
        }
    })
    .await
    .unwrap();

    let request = |caller: &'static str, target, method: &'static str, params: Value| {
        let handler = TetherMcp::new_for_target(runtime.clone(), caller, target);
        async move {
            let message = serde_json::from_value(
                json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
            )
            .unwrap();
            let (transport, mut responses) = rmcp::transport::OneshotTransport::new(message);
            let _service = rmcp::service::serve_directly(
                handler,
                transport,
                Some(rmcp::model::ClientConfig::default()),
            );
            serde_json::to_value(
                tokio::time::timeout(WAIT, responses.recv())
                    .await
                    .unwrap()
                    .unwrap(),
            )
            .unwrap()
        }
    };
    let list =
        request("synthetic-bot", ToolTarget::Bots, "tools/list", json!({})).await["result"].clone();
    assert!(!list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == "probe.local"));
    let runner_tools = request("local-runner", ToolTarget::Runners, "tools/list", json!({})).await
        ["result"]
        .clone();
    let tools = runner_tools["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "probe.local");
    assert_eq!(
        tools[0]["annotations"],
        json!({"readOnlyHint":false,"openWorldHint":true})
    );
    assert_eq!(
        request(
            "local-runner",
            ToolTarget::Runners,
            "tools/call",
            json!({"name":"probe.local","arguments":{"mode":"runner"}})
        )
        .await["result"]["structuredContent"],
        json!({"caller":"local-runner","name":"local"})
    );
    let event = audit.try_recv().unwrap();
    assert!(event.ok && event.bot_id == "local-runner" && event.tool_name == "probe.local");

    for (endpoint, target, other, caller, hidden_tool) in [
        (
            ToolTarget::Bots,
            "bots",
            "runners",
            "synthetic-bot",
            "probe.local",
        ),
        (
            ToolTarget::Runners,
            "runners",
            "bots",
            "local-runner",
            "probe.echo",
        ),
    ] {
        let uri = format!("probe://{target}");
        let listed = request(caller, endpoint, "resources/list", json!({})).await["result"].clone();
        let resources = listed["resources"].as_array().unwrap();
        assert_eq!(resources.len(), 1);
        assert_eq!(resources[0]["uri"], uri);
        assert_eq!(resources[0]["name"], target);
        assert_eq!(resources[0]["mimeType"], "text/plain");
        let read =
            request(caller, endpoint, "resources/read", json!({"uri":uri})).await["result"].clone();
        assert_eq!(
            read["contents"],
            json!([
                {"uri":uri,"mimeType":"text/plain","text":caller},
                {"uri":uri,"mimeType":"application/octet-stream","blob":"YQ=="}
            ])
        );
        let denied = request(
            caller,
            endpoint,
            "resources/read",
            json!({"uri":format!("probe://{other}")}),
        )
        .await;
        assert_eq!(
            denied["error"]["message"],
            format!("未找到资源: probe://{other}")
        );
        let denied = request(
            caller,
            endpoint,
            "tools/call",
            json!({"name":hidden_tool,"arguments":{"mode":"hidden"}}),
        )
        .await;
        assert!(denied["error"].is_object(), "{denied}");
        let event = audit.try_recv().unwrap();
        assert!(!event.ok && event.bot_id == caller && event.tool_name == hidden_tool);
    }
    let echoed = request(
        "synthetic-bot",
        ToolTarget::Bots,
        "tools/call",
        json!({"name":"probe.echo","arguments":{"mode":"echo"}}),
    )
    .await["result"]
        .clone();
    let content = echoed["content"].as_array().unwrap();
    assert_eq!(content.len(), 4);
    assert_eq!(content[0], json!({"type":"text","text":"echo"}));
    assert_eq!(
        content[1],
        json!({"type":"image","data":"YQ==","mimeType":"image/png"})
    );
    assert_eq!(
        content[2],
        json!({"type":"resource","resource":{"uri":"probe://text","mimeType":"text/plain","text":"echo"}})
    );
    assert_eq!(content[3]["type"], "resource_link");
    assert_eq!(content[3]["uri"], "probe://link");
    let event = audit.try_recv().unwrap();
    assert!(event.ok && event.bot_id == "synthetic-bot" && event.tool_name == "probe.echo");
    assert_eq!(event.summary, "echo");
    assert!(event.timestamp_ms > 0);
    assert_eq!(
        echoed["structuredContent"],
        json!({"caller":"synthetic-bot","name":"echo"})
    );
    host.stop_plugin("probe").await.unwrap();
}

fn test_session(id: &str, workspace_id: &str) -> Session {
    Session {
        id: id.into(),
        title: "测试会话".into(),
        title_customized: false,
        workspace_id: workspace_id.into(),
        runner_id: "synthetic".into(),
        has_bot_prompt: false,
        owner_plugin: None,
        origin: SessionOrigin::Local,
        status: SessionStatus::Idle,
        external_session_id: None,
        model: None,
        thinking_level: None,
        service_tier: None,
        permission_mode: None,
        unread: false,
        created_at_ms: 1,
        updated_at_ms: 2,
        last_attention_at_ms: None,
    }
}

#[test]
fn terminal_notification_skips_timeline_for_local_and_owned_sessions() {
    let mut session = test_session("session", "workspace");
    let update = RequestUpdate {
        session_id: session.id.clone(),
        request_id: "request".into(),
        status: SessionStatus::Completed,
        error: None,
    };
    assert!(!update.belongs_to(&session, "dot", || panic!("读取了纯本地会话时间线")));

    session.has_bot_prompt = true;
    session.origin = SessionOrigin::Bot {
        bot_id: "dot".into(),
    };
    assert!(update.belongs_to(&session, "dot", || panic!("读取了本 Bot 会话时间线")));

    session.origin = SessionOrigin::Local;
    for (sender, request, expected) in [
        ("dot", "request", true),
        ("dot", "past-request", false),
        ("grok", "request", false),
    ] {
        assert_eq!(
            update.belongs_to(&session, "dot", || {
                Ok((
                    session.clone(),
                    vec![SessionEvent {
                        id: "prompt".into(),
                        session_id: session.id.clone(),
                        request_id: Some(request.into()),
                        timestamp_ms: 0,
                        kind: SessionEventKind::Prompt {
                            sender: sender.into(),
                            text: "继续".into(),
                            images: Vec::new(),
                        },
                    }],
                ))
            }),
            expected
        );
    }
}

#[tokio::test]
async fn idle_server_can_shut_down_with_runtime_alive() {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let server = McpServer::start(runtime.clone(), McpServerOptions::new("dot", 0))
        .await
        .unwrap();
    tokio::time::timeout(WAIT, server.shutdown())
        .await
        .unwrap()
        .unwrap();
    assert!(runtime.list_sessions().unwrap().is_empty());
}

#[tokio::test]
async fn session_list_filters_only_for_nonempty_workspace_ids() {
    let store = SqliteStore::open_in_memory().unwrap();
    for ws in ["primary", "secondary"] {
        store
            .create_workspace(&tether_core::Workspace {
                id: ws.into(),
                name: ws.into(),
                path: format!("/{ws}").into(),
                access_mode: AccessMode::ReadOnly,
                default_runner: None,
                group_id: None,
                sort_order: 0,
            })
            .unwrap();
    }
    for (i, (id, ws, owner)) in [
        ("older", "primary", None),
        ("other", "secondary", None),
        ("newest", "primary", None),
        ("managed", "primary", Some("example")),
    ]
    .into_iter()
    .enumerate()
    {
        let mut session = test_session(id, ws);
        session.updated_at_ms = i as i64;
        session.owner_plugin = owner.map(str::to_owned);
        store.create_session(&session).unwrap();
    }
    let handler = TetherMcp::new(Arc::new(TetherRuntime::new(store).unwrap()), "bot");
    for (args, expected) in [
        (
            json!({"scope":"all"}),
            vec!["managed", "newest", "other", "older"],
        ),
        (json!({"scope":"plugin"}), vec!["managed"]),
        (json!({"owner_plugin":"example"}), vec!["managed"]),
        (json!({"owner_plugin":"unknown"}), vec![]),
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
        let result = handler
            .list_sessions(Parameters(args))
            .await
            .unwrap()
            .structured_content
            .unwrap();
        let ids: Vec<_> = result["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|session| session["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, expected);
    }
    for (args, n) in [
        (json!({}), 3),
        (json!({"scope":"all"}), 4),
        (json!({"owner_plugin":"example"}), 1),
        (json!({"scope":"plugin"}), 1),
    ] {
        let page = handler
            .list_session_changes(Parameters(serde_json::from_value(args).unwrap()))
            .await
            .unwrap()
            .structured_content
            .unwrap();
        assert_eq!(page["changes"].as_array().unwrap().len(), n);
        if n == 1 {
            assert_eq!(page["changes"][0]["session"]["owner_plugin"], "example");
            assert!(page["changes"][0]["session"]["unread"].is_boolean());
        }
    }
    let conflict = json!({"scope":"main","owner_plugin":"example"});
    assert_eq!(
        handler
            .list_sessions(Parameters(
                serde_json::from_value(conflict.clone()).unwrap()
            ))
            .await
            .unwrap_err()
            .code
            .0,
        -32602
    );
    assert_eq!(
        handler
            .list_session_changes(Parameters(serde_json::from_value(conflict).unwrap()))
            .await
            .unwrap_err()
            .code
            .0,
        -32602
    );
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
                call_id: None,
                kind: None,
                status: None,
                locations: vec![],
                content: vec![],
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

    pub(crate) fn initialization(&self) -> RequestBuilder {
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

    pub(crate) async fn rpc(&self, method: &str, params: Value) -> Value {
        let message = self.rpc_envelope(method, params).await;
        assert!(message.get("error").is_none(), "{message}");
        message["result"].clone()
    }

    async fn rpc_envelope(&self, method: &str, params: Value) -> Value {
        rpc_message(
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
    let message = rpc_message(response).await;
    assert!(message.get("error").is_none(), "{message}");
    message["result"].clone()
}

async fn rpc_message(response: reqwest::Response) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().await.unwrap();
    if body.trim_start().starts_with('{') {
        serde_json::from_str::<Value>(&body).unwrap()
    } else {
        body.lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
            .find(|value| value.get("id").is_some())
            .unwrap_or_else(|| panic!("缺少 JSON-RPC 响应: {body}"))
    }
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
    available: AtomicBool,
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
            available: self.available.load(Ordering::Relaxed),
            detected_models: vec!["mock-model".into(), "fixed-model".into()],
            thinking_levels: vec!["high".into()],
            default_model: Some("mock-model".into()),
            default_thinking_level: Some("high".into()),
            model_thinking_levels: [("fixed-model".into(), Vec::new())].into(),
            model_service_tiers: [(
                "mock-model".into(),
                vec![tether_core::ServiceTierOption {
                    id: "default".into(),
                    label: "标准".into(),
                    description: None,
                }],
            )]
            .into(),
            model_default_service_tiers: [("mock-model".into(), "default".into())].into(),
            supports_images: false,
            supports_steer: false,
            brand: None,
            ..RunnerInfo::default()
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
                call_id: None,
                kind: None,
                status: None,
                locations: vec![],
                content: vec![],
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
async fn start_session_reuses_runner_cache_until_requested_runner_is_missing() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let (started, mut calls) = async_mpsc::unbounded_channel();
    runtime.register_runner(Arc::new(MockRunner {
        id: "first",
        available: AtomicBool::new(true),
        started: started.clone(),
    }));
    let handler = TetherMcp::new(runtime.clone(), "dot");
    let events = runtime.subscribe();

    for (runner_id, expected_runner, should_detect) in [
        (None, "first", true),
        (None, "first", false),
        (Some("first"), "first", false),
        (Some("second"), "second", true),
    ] {
        if expected_runner == "second" {
            runtime.register_runner(Arc::new(MockRunner {
                id: "second",
                available: AtomicBool::new(true),
                started: started.clone(),
            }));
        }
        let accepted = handler
            .start_session(Parameters(StartSession {
                workspace_id: workspace.id.clone(),
                runner_id: runner_id.map(str::to_owned),
                prompt: "开始".into(),
                title: None,
                model: None,
                thinking_level: None,
                service_tier: None,
            }))
            .await
            .unwrap()
            .structured_content
            .unwrap();
        let session = runtime
            .get_session(accepted["session_id"].as_str().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(session.runner_id, expected_runner);
        let probes = events
            .try_iter()
            .filter(|event| matches!(event, RuntimeEvent::RunnerListUpdated(_)))
            .count();
        assert_eq!(probes, usize::from(should_detect));
        let call = tokio::time::timeout(WAIT, calls.recv())
            .await
            .unwrap()
            .unwrap();
        call.finish.send(true).unwrap();
    }
}

#[tokio::test]
async fn start_session_redetects_unavailable_runners_and_expired_successes() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let (started, mut calls) = async_mpsc::unbounded_channel();
    let runner = Arc::new(MockRunner {
        id: "synthetic",
        available: AtomicBool::new(false),
        started,
    });
    runtime.register_runner(runner.clone());
    runtime
        .update_workspace_default_runner(&workspace.id, Some("synthetic"))
        .unwrap();
    let handler = TetherMcp::new(runtime.clone(), "dot");
    handler.list_runners().await.unwrap();
    assert!(!runtime.runners()[0].available);

    for (runner_id, available, expire_cache) in [
        (Some("synthetic"), true, false),
        (None, false, true),
        (None, true, false),
    ] {
        {
            let mut expires_at = handler.state.runner_cache_expires_at.lock().unwrap();
            assert!(Instant::now() < *expires_at);
            if expire_cache {
                *expires_at = Instant::now();
            }
        }
        assert_ne!(runtime.runners()[0].available, available);
        runner.available.store(available, Ordering::Relaxed);
        let result = handler
            .start_session(Parameters(StartSession {
                workspace_id: workspace.id.clone(),
                runner_id: runner_id.map(str::to_owned),
                prompt: "开始".into(),
                title: None,
                model: None,
                thinking_level: None,
                service_tier: None,
            }))
            .await;
        assert_eq!(runtime.runners()[0].available, available);
        if available {
            let accepted = result.unwrap().structured_content.unwrap();
            let call = tokio::time::timeout(WAIT, calls.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(accepted["session_id"], call.request.session_id);
            call.finish.send(true).unwrap();
        } else {
            assert_eq!(
                result.unwrap_err().message,
                "没有可用的指定执行器或默认执行器"
            );
        }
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
        available: AtomicBool::new(true),
        started,
    }));
    let handler = TetherMcp::new(runtime.clone(), "synthetic-bot");
    for (
        requested_model,
        requested_level,
        requested_tier,
        expected_model,
        expected_level,
        expected_tier,
    ) in [
        (
            None,
            None,
            None,
            "mock-model",
            Some("high"),
            Some("default"),
        ),
        (Some("fixed-model"), None, None, "fixed-model", None, None),
        (
            None,
            Some("low"),
            Some("priority"),
            "mock-model",
            Some("low"),
            Some("priority"),
        ),
    ] {
        let result = handler
            .start_session(Parameters(StartSession {
                workspace_id: workspace.id.clone(),
                runner_id: None,
                prompt: "开始".into(),
                title: None,
                model: requested_model.map(str::to_owned),
                thinking_level: requested_level.map(str::to_owned),
                service_tier: requested_tier.map(str::to_owned),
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
        assert_eq!(call.request.service_tier.as_deref(), expected_tier);
        assert!(events.try_iter().any(
            |event| matches!(event, RuntimeEvent::SessionUpserted(session)
            if session.id == session_id && session.status == SessionStatus::Idle
                && session.model.as_deref() == Some(expected_model)
                && session.thinking_level.as_deref() == expected_level
                && session.service_tier.as_deref() == expected_tier)
        ));
        call.finish.send(true).unwrap();
    }
}

#[tokio::test]
async fn list_session_changes_returns_paginated_deltas_and_tombstones() {
    let first_dir = tempfile::tempdir().unwrap();
    let second_dir = tempfile::tempdir().unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let ws_a = runtime
        .add_workspace(first_dir.path(), AccessMode::ReadOnly)
        .unwrap();
    let ws_b = runtime
        .add_workspace(second_dir.path(), AccessMode::ReadOnly)
        .unwrap();
    let (started, _calls) = async_mpsc::unbounded_channel();
    runtime.register_runner(Arc::new(MockRunner {
        id: "synthetic",
        available: AtomicBool::new(true),
        started,
    }));
    let handler = TetherMcp::new(runtime.clone(), "synthetic-bot");

    let s1 = runtime
        .create_session(
            &ws_a.id,
            "synthetic",
            SessionOrigin::Local,
            "任务一",
            None,
            None,
        )
        .unwrap();
    let s2 = runtime
        .create_session(
            &ws_b.id,
            "synthetic",
            SessionOrigin::Local,
            "任务二",
            None,
            None,
        )
        .unwrap();

    let first_page = handler
        .list_session_changes(Parameters(ListSessionChanges {
            scope: None,
            owner_plugin: None,
            cursor: None,
            limit: Some(1),
            workspace_id: None,
        }))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(first_page["has_more"], true);
    assert_eq!(first_page["changes"].as_array().unwrap().len(), 1);
    assert_eq!(first_page["changes"][0]["kind"], "created");
    assert_eq!(first_page["changes"][0]["session_id"], s1.id);
    assert_eq!(first_page["changes"][0]["session"]["title"], "任务一");

    let cursor1 = first_page["next_cursor"].as_u64().unwrap();
    let second_page = handler
        .list_session_changes(Parameters(ListSessionChanges {
            scope: None,
            owner_plugin: None,
            cursor: Some(cursor1),
            limit: Some(10),
            workspace_id: None,
        }))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(second_page["has_more"], false);
    assert_eq!(second_page["changes"].as_array().unwrap().len(), 1);
    assert_eq!(second_page["changes"][0]["session_id"], s2.id);

    let cursor2 = second_page["next_cursor"].as_u64().unwrap();
    runtime
        .update_session(
            &s1.id,
            tether_core::SessionUpdate {
                title: Some("任务一（已更新）".into()),
                ..Default::default()
            },
        )
        .unwrap();
    runtime.delete_session(&s2.id).unwrap();

    let ws_a_delta = handler
        .list_session_changes(Parameters(ListSessionChanges {
            scope: None,
            owner_plugin: None,
            cursor: Some(cursor2),
            limit: Some(10),
            workspace_id: Some(ws_a.id.clone()),
        }))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(ws_a_delta["changes"].as_array().unwrap().len(), 1);
    assert_eq!(ws_a_delta["changes"][0]["kind"], "updated");
    assert_eq!(
        ws_a_delta["changes"][0]["session"]["title"],
        "任务一（已更新）"
    );

    let all_delta = handler
        .list_session_changes(Parameters(ListSessionChanges {
            scope: None,
            owner_plugin: None,
            cursor: Some(cursor2),
            limit: Some(10),
            workspace_id: None,
        }))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(all_delta["changes"].as_array().unwrap().len(), 2);
    assert_eq!(all_delta["changes"][1]["kind"], "deleted");
    assert_eq!(all_delta["changes"][1]["session_id"], s2.id);
    assert!(all_delta["changes"][1]["session"].is_null());

    let caught_up = handler
        .list_session_changes(Parameters(ListSessionChanges {
            scope: None,
            owner_plugin: None,
            cursor: all_delta["next_cursor"].as_u64(),
            limit: Some(10),
            workspace_id: None,
        }))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert!(caught_up["changes"].as_array().unwrap().is_empty());
    assert_eq!(caught_up["has_more"], false);
}

#[tokio::test]
async fn streamable_http_runs_a_bot_session_and_local_user_resumes_it() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = Workspace {
        id: "allowed".into(),
        name: "授权项目".into(),
        path: directory.path().canonicalize().unwrap(),
        access_mode: AccessMode::ReadOnly,
        default_runner: Some("preferred".into()),
        group_id: None,
        sort_order: 0,
    };
    let store = SqliteStore::open_in_memory().unwrap();
    store.create_workspace(&workspace).unwrap();
    let runtime = Arc::new(TetherRuntime::new(store).unwrap());
    let events = runtime.subscribe();
    let (started, mut calls) = async_mpsc::unbounded_channel();
    for id in ["first", "preferred"] {
        runtime.register_runner(Arc::new(MockRunner {
            id,
            available: AtomicBool::new(true),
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
            "list_session_changes",
            "start_session",
            "send_message",
            "get_request_result",
            "get_session_history",
            "cancel_request",
        ]
        .into()
    );
    for tool in tools["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        let read_only = !matches!(name, "start_session" | "send_message" | "cancel_request");
        assert_eq!(
            tool["annotations"],
            json!({
                "readOnlyHint": read_only,
                "destructiveHint": !read_only,
                "idempotentHint": read_only,
                "openWorldHint": matches!(name, "start_session" | "send_message"),
            }),
            "{name}"
        );
    }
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

    let expected_origin = SessionOrigin::Bot {
        bot_id: "dot".into(),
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
            "owner_plugin":null,"unread":false,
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
    let config_path = directory.path().join("bots.json");
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let (started, mut calls) = async_mpsc::unbounded_channel();
    runtime.register_runner(Arc::new(MockRunner {
        id: "synthetic",
        available: AtomicBool::new(true),
        started,
    }));
    let events = runtime.subscribe();
    let adapter: Arc<dyn BotAdapter> = Arc::new(GrokBotAdapter::new(runtime.clone()));
    let secrets = Arc::new(MemorySecretStore::default());
    let manager = BotManager::open(&config_path, secrets.clone(), [adapter]).unwrap();
    let mut status = manager.subscribe_status("grok").unwrap();

    assert!(
        matches!(manager.connect("grok").await, Err(BotError::InvalidConfig(message)) if message.contains("Bearer Token"))
    );
    assert_eq!(status.borrow().state, BotConnectionState::Disconnected);
    manager
        .set_config_value(
            "grok",
            "bearer_token",
            Some(BotConfigValue::Text(TOKEN.into())),
        )
        .unwrap();
    manager
        .set_config_value(
            "grok",
            "public_base_url",
            Some(BotConfigValue::Text(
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
    assert_eq!(ready.state, BotConnectionState::LocalReady);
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
    assert_eq!(status.borrow().state, BotConnectionState::LocalReady);
    let mut client = TestClient::new(local.into(), Some(TOKEN));
    client.initialize().await;
    let accepted = client.call("start_session", json!({"workspace_id": workspace.id, "runner_id": "synthetic", "prompt": "Grok 合成指令"})).await;
    let session_id = accepted["session_id"].as_str().unwrap();
    let origin = SessionOrigin::Bot {
        bot_id: "grok".into(),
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
        status.wait_for(|status| status.state == BotConnectionState::Connected),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    assert_eq!(connected.detail.as_deref(), Some(detail.as_str()));

    manager.disconnect("grok").await.unwrap();
    assert_eq!(status.borrow().state, BotConnectionState::Disconnected);
    // 原客户端仍可能复用尚未察觉关闭的 HTTP 连接。
    client
        .initialization()
        .send()
        .await
        .expect_err("断开后原客户端不应收到 HTTP 响应");
    let error = TestClient::new(local.into(), Some(TOKEN))
        .initialization()
        .send()
        .await
        .expect_err("断开后监听端口不应接受新连接");
    assert!(error.is_connect(), "新客户端应在建立连接时失败：{error:?}");
}

#[tokio::test]
async fn group_controls_reject_runner_calls_and_keep_secret_answers_out_of_mcp_audit() {
    use tether_core::{RunnerControl, RunnerQuestionRequest, UserQuestion, UserQuestionResponse};
    use tether_plugins::{
        settings::{MemorySecretStore as PluginSecrets, PluginSettingsStore},
        PluginHost,
    };

    const SECRET: &str = "synthetic-secret-62851";
    struct QuestionRunner;
    impl AgentRunner for QuestionRunner {
        fn id(&self) -> &str {
            "question-runner"
        }
        fn detect(&self) -> RunnerInfo {
            RunnerInfo {
                id: self.id().into(),
                display_name: "问答执行器".into(),
                available: true,
                ..Default::default()
            }
        }
        fn run(
            &self,
            _: RunnerRequest,
            _: &tether_core::CancellationToken,
            _: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
        ) -> Result<RunnerOutcome, RunnerError> {
            unreachable!("交互请求应通过 run_with_control 交付")
        }
        fn run_with_control(
            &self,
            _: RunnerRequest,
            control: &RunnerControl,
            emit: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
        ) -> Result<RunnerOutcome, RunnerError> {
            let answer = control.register_question("login");
            emit(RunnerEvent::QuestionRequested(RunnerQuestionRequest {
                question_id: "login".into(),
                message: None,
                questions: vec![UserQuestion {
                    id: "password".into(),
                    header: None,
                    prompt: "测试口令".into(),
                    options: vec![],
                    multi_select: false,
                    allow_custom: true,
                    secret: true,
                }],
            }))?;
            let reply = answer
                .recv_timeout(WAIT)
                .map_err(|e| RunnerError::Runtime(e.to_string()))?;
            if !matches!(reply,UserQuestionResponse::Submitted(items) if items.len()==1 && items[0].custom_text.as_deref()==Some(SECRET))
            {
                return Err(RunnerError::Runtime("未收到预期口令".into()));
            }
            Ok(RunnerOutcome::Completed {
                summary: "已确认".into(),
                changed_files: vec![],
            })
        }
        fn terminal_handoff_command(&self, _: &str) -> Option<String> {
            None
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    runtime.register_available_runner(Arc::new(QuestionRunner), QuestionRunner.detect());
    let workspace = runtime
        .add_workspace(temp.path(), AccessMode::ReadOnly)
        .unwrap();
    let host = Arc::new(PluginHost::discover_in_with_settings(
        runtime.clone(),
        [concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins")],
        PluginSettingsStore::new(
            temp.path().join("settings.json"),
            Arc::new(PluginSecrets::default()),
        ),
    ));
    let events = runtime.subscribe();
    let weak = Arc::downgrade(&host);
    thread::spawn(move || {
        while let (Ok(event), Some(host)) = (events.recv(), weak.upgrade()) {
            host.push_runtime_event(event);
        }
    });
    let mut changes = runtime.bot_tools.subscribe();
    host.start_plugin("agent-group").await.unwrap();
    tokio::time::timeout(WAIT, async {
        while runtime.bot_tools.get("agent-group.create_group").is_none() {
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();

    // 同名调用方连接不同端点。已知私有工具全名也不能从执行器调用。
    let runner = McpServer::start(
        runtime.clone(),
        McpServerOptions::for_target("dot", 0, ToolTarget::Runners),
    )
    .await
    .unwrap();
    let mut client = TestClient::new(runner.endpoint(), None);
    client.initialize().await;
    for name in [
        "list_pending_controls",
        "respond_approval",
        "answer_question",
        "create_group",
        "update_group",
        "add_member",
        "remove_member",
        "rename_topic",
        "mark_topic_read",
    ] {
        let name = format!("agent-group.{name}");
        let denied = client
            .rpc_envelope("tools/call", json!({"name":name,"arguments":{}}))
            .await;
        assert_eq!(denied["error"]["message"], format!("未找到工具: {name}"));
    }
    runner.shutdown().await.unwrap();

    let server = McpServer::start(runtime.clone(), McpServerOptions::new("dot", 0))
        .await
        .unwrap();
    let mut client = TestClient::new(server.endpoint(), None);
    client.initialize().await;
    let group = client
        .call(
            "agent-group.create_group",
            json!({
                "name":"审计验证","workspace_id":workspace.id,
                "members":[{"display_name":"执行者","runner_id":"question-runner"}]
            }),
        )
        .await;
    let gid = &group["group"]["id"];
    client
        .call(
            "agent-group.post_group_message",
            json!({"group_id":gid,"content":"@执行者 请确认口令"}),
        )
        .await;
    let card = tokio::time::timeout(WAIT, async {
        loop {
            let result = client
                .call("agent-group.list_pending_controls", json!({"group_id":gid}))
                .await;
            if let Some(card) = result["controls"].as_array().unwrap().first() {
                break card.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(card["questions"][0]["secret"], true);
    let sid = card["session_id"].as_str().unwrap();
    assert_eq!(
        client.call("list_sessions", json!({})).await["sessions"],
        json!([])
    );
    let managed = client
        .call("list_sessions", json!({"owner_plugin":"agent-group"}))
        .await;
    assert_eq!(managed["sessions"][0]["id"], sid);
    assert_eq!(managed["sessions"][0]["owner_plugin"], "agent-group");
    assert_eq!(
        client.call("list_session_changes", json!({})).await["changes"],
        json!([])
    );
    let changes = client
        .call("list_session_changes", json!({"scope":"plugin"}))
        .await;
    assert_eq!(changes["changes"][0]["session_id"], sid);
    let mut audit = runtime.bot_tools.subscribe_audit();
    // 重放已失效的问答，成功和失败路径都不能回显原始参数。
    for success in [true, false] {
        let reply = client
            .rpc(
                "tools/call",
                json!({"name":"agent-group.answer_question","arguments":{
                    "group_id":gid,"session_id":sid,"question_id":card["question_id"],
                    "answers":[{"id":"password","custom_text":SECRET}]
                }}),
            )
            .await;
        assert!(!reply.to_string().contains(SECRET));
        assert_eq!(reply["isError"] != true, success);
        let event = audit.try_recv().unwrap();
        assert_eq!(event.tool_name, "agent-group.answer_question");
        assert_eq!(event.ok, success);
        assert!(!event.summary.contains(SECRET));
    }
    tokio::time::timeout(WAIT, async {
        loop {
            let status = runtime.get_session(sid).unwrap().unwrap().status;
            if status != SessionStatus::Running {
                assert_eq!(status, SessionStatus::Completed);
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    server.shutdown().await.unwrap();
    assert!(host.stop_all().await.is_empty());
}
pub(crate) mod events;

#[tokio::test]
async fn runner_identity_follows_each_http_request_and_audit() {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let (_root, host) = probe_plugin(runtime.clone());
    let mut changed = runtime.bot_tools.subscribe();
    let mut audit = runtime.bot_tools.subscribe_audit();
    host.start_plugin("probe").await.unwrap();
    tokio::time::timeout(WAIT, async {
        while runtime
            .bot_tools
            .get_resource_for(ToolTarget::Runners, "probe://runners")
            .is_none()
        {
            changed.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    let mut options = McpServerOptions::for_target("local-runner", 0, ToolTarget::Runners);
    options.bearer_validator = Some(BearerValidator {
        validate: Arc::new(|token| {
            let id = match token {
                "a" => "first",
                "b" => "second",
                _ => return None,
            };
            Some(SubscriptionPrincipal {
                bot_id: id.into(),
                principal_id: "test".into(),
            })
        }),
        challenge: HeaderValue::from_static("Bearer"),
    });
    let server = McpServer::start(runtime, options).await.unwrap();
    let mut first = TestClient::new(server.endpoint(), Some("a"));
    let mut second = TestClient::new(server.endpoint(), Some("b"));
    tokio::join!(first.initialize(), second.initialize());
    let check = async |client: &TestClient, id: &str| {
        let tool = client
            .rpc(
                "tools/call",
                json!({"name":"probe.local","arguments":{"mode":"ok"}}),
            )
            .await;
        assert_eq!(tool["structuredContent"]["caller"], id);
        let resource = client
            .rpc("resources/read", json!({"uri":"probe://runners"}))
            .await;
        assert_eq!(resource["contents"][0]["text"], id);
    };
    tokio::join!(check(&first, "first"), check(&second, "second"));
    let mut records = vec![];
    for _ in 0..4 {
        let event = audit.try_recv().unwrap();
        assert!(event.ok);
        records.push((event.bot_id, event.tool_name));
    }
    records.sort();
    for (i, id) in ["first", "second"].into_iter().enumerate() {
        assert_eq!(records[i * 2], (id.into(), "probe.local".into()));
        assert_eq!(records[i * 2 + 1], (id.into(), "resources/read".into()));
    }
    first.bearer = Some("b".into());
    check(&first, "second").await;
    for name in ["probe.echo", "start_session"] {
        let denied = first
            .rpc_envelope("tools/call", json!({"name":name,"arguments":{}}))
            .await;
        assert_eq!(denied["error"]["message"], format!("未找到工具: {name}"));
    }
    server.shutdown().await.unwrap();
    host.stop_plugin("probe").await.unwrap();
}

#[tokio::test]
async fn runner_dynamic_identity_rejects_missing_request_principal() {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    for (method, params) in [
        ("tools/call", json!({"name":"probe.local","arguments":{}})),
        ("resources/read", json!({"uri":"probe://runners"})),
    ] {
        let mut handler =
            TetherMcp::new_for_target(runtime.clone(), "local-runner", ToolTarget::Runners);
        Arc::get_mut(&mut handler.state).unwrap().request_identity = true;
        let message =
            serde_json::from_value(json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
                .unwrap();
        let (transport, mut responses) = rmcp::transport::OneshotTransport::new(message);
        let _service = rmcp::service::serve_directly(
            handler,
            transport,
            Some(rmcp::model::ClientConfig::default()),
        );
        let response = serde_json::to_value(
            tokio::time::timeout(WAIT, responses.recv())
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(response["error"]["message"], "Runner MCP 缺少可信会话身份");
    }
}

#[test]
fn bot_tool_snapshots_are_summary_only_and_do_not_regress() {
    let mut turn = Turn::new(Some("r".into()), SessionStatus::Running);
    for (id, status) in [
        ("a", "pending"),
        ("b", "in_progress"),
        ("b", "failed"),
        ("a", "completed"),
        ("a", "in_progress"),
    ] {
        turn.apply(serde_json::from_value(json!({"type":"tool_call","tool_name":"sh","summary":"检查","status":status,"call_id":id,
            "content":[{"type":"terminal","output":"private"},{"type":"diff","path":"x","old_text":"private","new_text":"private"}]
        })).unwrap());
    }
    assert_eq!(turn.tool_calls.len(), 2);
    assert_eq!(turn.tool_calls[0]["ok"], true);
    assert_eq!(turn.tool_calls[1]["ok"], false);
    assert!(!serde_json::to_string(&turn).unwrap().contains("private"));
}
