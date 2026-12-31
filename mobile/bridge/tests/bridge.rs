use std::collections::HashMap;
use std::process::Stdio;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{accept_async, WebSocketStream};
use url::Url;

const WAIT: Duration = Duration::from_secs(8);

struct Host {
    send: mpsc::Sender<Value>,
    receive: mpsc::UnboundedReceiver<Value>,
}

impl Host {
    async fn event(&self, event: &str, params: Value) {
        self.send
            .send(json!({"event": event, "params": params}))
            .await
            .unwrap();
    }

    async fn find(&mut self, description: &str, predicate: impl Fn(&Value) -> bool) -> Value {
        timeout(WAIT, async {
            while let Some(frame) = self.receive.recv().await {
                if predicate(&frame) {
                    return frame;
                }
            }
            panic!("plugin closed stdout while waiting for {description}");
        })
        .await
        .unwrap_or_else(|_| panic!("plugin did not send {description}"))
    }
}

async fn run_host(
    mut stdin: ChildStdin,
    stdout: ChildStdout,
    mut events: mpsc::Receiver<Value>,
    observed: mpsc::UnboundedSender<Value>,
) {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let mut stdout = BufReader::new(stdout).lines();
    let mut secrets = HashMap::new();
    let mut sessions: Vec<Value> = Vec::new();
    let mut workspaces: Vec<Value> = Vec::new();
    let mut workspace_groups: Vec<Value> = Vec::new();
    let mut runners: Vec<Value> = Vec::new();
    let mut accounts: Vec<Value> = Vec::new();
    loop {
        let to_plugin = tokio::select! {
            event = events.recv() => {
                let Some(event) = event else { break };
                match event["event"].as_str() {
                    Some("host.init") => {
                        let snapshot = &event["params"]["snapshot"];
                        sessions = snapshot["sessions"].as_array().cloned().unwrap_or_default();
                        workspaces = snapshot["workspaces"].as_array().cloned().unwrap_or_default();
                        workspace_groups = snapshot["workspace_groups"].as_array().cloned().unwrap_or_default();
                        runners = snapshot["runners"].as_array().cloned().unwrap_or_default();
                        accounts = snapshot["accounts"].as_array().cloned().unwrap_or_default();
                    }
                    Some("core.session_updated") => {
                        let session = event["params"]["session"].clone();
                        if let Some(id) = session["id"].as_str() {
                            if let Some(existing) = sessions.iter_mut().find(|item| item["id"] == id) {
                                *existing = session;
                            } else {
                                sessions.push(session);
                            }
                        }
                    }
                    Some("core.session_deleted") => {
                        if let Some(id) = event["params"]["session_id"].as_str() {
                            sessions.retain(|item| item["id"] != id);
                        }
                    }
                    Some("core.workspace_changed") => {
                        workspaces = event["params"]["workspaces"].as_array().cloned().unwrap_or_default();
                        workspace_groups = event["params"]["workspace_groups"].as_array().cloned().unwrap_or_default();
                        sessions.retain(|item| {
                            let ws = &item["workspace_id"];
                            workspaces.iter().any(|w| &w["id"] == ws)
                        });
                    }
                    _ => {}
                }
                event
            }
            line = stdout.next_line() => {
                let Some(line) = line.unwrap() else { break };
                let frame: Value = serde_json::from_str(&line).unwrap();
                validator.validate(&frame).unwrap();
                if frame["event"] == "ui.render" {
                    assert!(matches!(frame["params"]["slot"].as_str(), Some("popover" | "settings_section")));
                }
                observed.send(frame.clone()).unwrap();
                let Some(method) = frame["method"].as_str() else { continue };
                let id = &frame["id"];
                let params = &frame["params"];
                let result = match method {
                    "events.subscribe" => json!({"topics": params["topics"]}),
                    "app.secrets_get" => {
                        json!({"value": secrets.get(params["key"].as_str().unwrap())})
                    }
                    "app.secrets_set" => {
                        secrets.insert(params["key"].as_str().unwrap().to_owned(), params["value"].clone());
                        json!({"ok": true})
                    }
                    "plugins.list" => json!({"plugins":[]}),
                    "bots.list" => json!({"bots": [{"id": "mobile", "display_name": "手机"}], "statuses": [{"bot_id":"mobile","display_name":"手机","state":"connected"}]}),
                    "core.list_sessions" => json!(sessions),
                    "core.list_workspaces" => json!(workspaces),
                    "core.list_workspace_groups" => json!(workspace_groups),
                    "core.list_runners" => json!(runners),
                    "core.list_accounts" => json!(accounts),
                    "core.list_pending_approvals" => json!({"s1": {"session_id": "s1", "id": "approve"}}),
                    "core.list_pending_questions" => json!({}),
                    "core.all_session_usages" => json!({"s1": {"total": 2}, "archived": {"total": 6}}),
                    "core.list_session_events" => {
                        assert_eq!(params, &json!({"session_id":"s1","before_id":"e2","limit":1}));
                        json!({"events":[{"id":"e1"}],"has_older":false,"has_newer":true})
                    }
                    "core.get_permission_mode" => json!("read_only"),
                    "core.create_session" => json!({"id": "s2", "title": params["title"], "origin": params["origin"]}),
                    _ => json!({"ok": true}),
                };
                if method == "core.get_session" {
                    json!({"id": id, "ok": false, "error": {"code": "not_found", "message": "未找到会话"}})
                } else {
                    json!({"id": id, "ok": true, "result": result})
                }
            }
        };
        let mut line = to_plugin.to_string().into_bytes();
        line.push(b'\n');
        stdin.write_all(&line).await.unwrap();
        stdin.flush().await.unwrap();
    }
}

fn node<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    find_node(root, "key", key)
}

fn find_node<'a>(root: &'a Value, field: &str, value: &str) -> Option<&'a Value> {
    if root[field] == value {
        return Some(root);
    }
    root["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, field, value))
}

fn render(frame: &Value, slot: &str) -> bool {
    frame["event"] == "ui.render" && frame["params"]["slot"] == slot
}

fn pixel_status(frame: &Value, status: &str) -> bool {
    render(frame, "popover")
        && node(&frame["params"]["root"], "device:pixel").is_some_and(|row| {
            find_node(row, "value", "Pixel").is_some() && find_node(row, "value", status).is_some()
        })
}

type Relay = WebSocketStream<TcpStream>;

async fn relay_send(relay: &mut Relay, frame: Value) {
    relay
        .send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

async fn relay_receive(relay: &mut Relay) -> Value {
    let message = timeout(WAIT, relay.next())
        .await
        .expect("no WebSocket frame")
        .unwrap()
        .unwrap();
    serde_json::from_str(&message.into_text().unwrap()).unwrap()
}

async fn phone_send(relay: &mut Relay, conn_id: &str, payload: Value) {
    relay_send(
        relay,
        json!({"type": "relay.forward", "conn_id": conn_id, "payload": payload}),
    )
    .await;
}

async fn phone_receive(relay: &mut Relay, conn_id: &str) -> Value {
    let frame = relay_receive(relay).await;
    assert_eq!(frame["type"], "relay.forward");
    assert_eq!(frame["conn_id"], conn_id);
    frame["payload"].clone()
}

async fn summary_after(relay: &mut Relay, conn_id: &str, event: &str, data: &Value) -> Value {
    let original = relay_receive(relay).await;
    assert_eq!(original["type"], "relay.broadcast");
    assert_eq!(original["conn_ids"], json!([conn_id]));
    assert_eq!(original["payload"]["event"], event);
    assert_eq!(&original["payload"]["data"], data);

    let summary = relay_receive(relay).await;
    assert_eq!(summary["type"], "relay.broadcast");
    assert_eq!(summary["conn_ids"], json!([conn_id]));
    assert_eq!(summary["payload"]["event"], "mobile.summary_updated");
    assert_eq!(
        summary["payload"]["seq"],
        original["payload"]["seq"].as_u64().unwrap() + 1
    );
    summary["payload"].clone()
}

#[tokio::test]
async fn pairs_authenticates_forwards_rpc_resumes_events_and_revokes_a_phone() {
    let data = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_url = format!("ws://{}", listener.local_addr().unwrap());
    let mut child = Command::new(env!("CARGO_BIN_EXE_tether-mobile-bridge"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (send, events) = mpsc::channel(8);
    let (observed, receive) = mpsc::unbounded_channel();
    let host_task = tokio::spawn(run_host(
        child.stdin.take().unwrap(),
        child.stdout.take().unwrap(),
        events,
        observed,
    ));
    let mut host = Host { send, receive };
    host.event("host.init", json!({
        "protocol_version": 3,
        "plugin_id": "mobile-bridge",
        "host_version": "9.1.2",
        "data_dir": data.path(),
        "cache_dir": data.path(),
        "app": {},
        "settings": {"lan_enabled":false, "relay_url": relay_url, "host_name": "开发 Mac", "relay_access_token": "a b?c", "auto_connect": true},
        "snapshot": {
            "workspaces": [{"id":"w1"},{"id":"w2"},{"id":"w3","name":"Archives"}],
            "workspace_groups": [], "runners": [{"id":"codex"},{"id":"agy"}], "accounts": [],
            "sessions": [
                {"id":"s1","workspace_id":"w1","title":"初始会话","status":"running","updated_at_ms":90},
                {"id":"recent","workspace_id":"w2","updated_at_ms":80},
                {"id":"archived","workspace_id":"w3","updated_at_ms":70},
            ]
        }
    })).await;
    host.event("ui.slot_state", json!({"slot": "popover", "visible": true}))
        .await;
    let persisted = host
        .find("new Keychain identity", |frame| {
            frame["method"] == "app.secrets_set" && frame["params"]["key"] == "host_identity"
        })
        .await;
    let identity: Value =
        serde_json::from_str(persisted["params"]["value"].as_str().unwrap()).unwrap();
    let host_id = identity["host_id"].as_str().unwrap();
    assert!(host_id.starts_with("mac-"));
    assert_eq!(
        hex::decode(identity["host_key"].as_str().unwrap())
            .unwrap()
            .len(),
        32
    );
    let (socket, _) = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    let mut relay = timeout(WAIT, accept_async(socket)).await.unwrap().unwrap();
    relay_send(
        &mut relay,
        json!({"type": "relay.host_ready", "host_id": host_id}),
    )
    .await;
    host.find("online settings section", |frame| {
        render(frame, "settings_section")
            && node(&frame["params"]["root"], "relay-status")
                .is_some_and(|n| n["label"] == "中继在线")
    })
    .await;

    host.event("ui.action", json!({
        "action_id": "mobile_status", "slot": "popover", "source": "header_action", "payload": null
    })).await;
    let popover = host
        .find("popover after header action", |frame| {
            render(frame, "popover") && node(&frame["params"]["root"], "empty").is_some()
        })
        .await;
    let root = &popover["params"]["root"];
    assert_eq!(node(root, "relay-status").unwrap()["value"], "中继在线");
    assert_eq!(node(root, "status-dot").unwrap()["tone"], "success");
    let settings = node(root, "settings").unwrap();
    assert_eq!(settings["icon"], "settings");
    assert_eq!(settings["icon_only"], true);
    for key in ["connection", "pairing", "devices"] {
        assert!(node(root, key).is_none());
    }
    host.find("settings section after header action", |frame| {
        render(frame, "settings_section")
    })
    .await;

    host.event("ui.action", json!({
        "action_id": settings["action_id"], "slot": "popover", "source": "button", "payload": null
    })).await;
    let navigate = host
        .find("settings navigation request", |frame| {
            frame["method"] == "app.navigate"
        })
        .await;
    assert_eq!(
        navigate["params"],
        json!({"view": "settings","plugin_id":"mobile-bridge"})
    );
    host.find("popover dismissal after navigation", |frame| {
        frame["event"] == "app.dismiss_popover"
    })
    .await;

    host.event("ui.action", json!({
        "action_id": "generate_pair_code", "slot": "settings_section", "source": "button", "payload": null
    })).await;
    let panel = host
        .find("pairing link", |frame| {
            render(frame, "settings_section")
                && node(&frame["params"]["root"], "pair-link").is_some()
        })
        .await;
    let root = &panel["params"]["root"];
    let details = find_node(root, "kind", "collapsible").unwrap();
    assert_eq!(details["default_open"], false);
    assert_eq!(details["title"], "查看原始配对链接（含访问令牌）");
    let link = node(details, "pair-link").unwrap();
    let link = Url::parse(link["content"].as_str().unwrap()).unwrap();
    assert_eq!((link.scheme(), link.host_str()), ("tether", Some("pair")));
    let query: HashMap<_, _> = link.query_pairs().collect();
    assert_eq!(query["host_id"], host_id);
    assert_eq!(query["relay"], relay_url);
    assert_eq!(query["access"], "a b?c");
    assert_eq!(query["name"], "开发 Mac");
    let code = &query["code"];
    assert_eq!(code.len(), 6);
    host.event("ui.action", json!({
        "action_id": "copy_pair_link", "slot": "settings_section", "source": "button", "payload": null
    })).await;
    let copied = host
        .find("copy pairing link", |frame| {
            frame["method"] == "app.clipboard_write"
        })
        .await;
    assert_eq!(copied["params"]["text"], link.as_str());
    host.find("copy success", |frame| {
        frame["event"] == "app.toast" && frame["params"]["message"] == "配对链接已复制"
    })
    .await;
    host.event(
        "ui.action",
        json!({"action_id":"open_pairing","slot":"popover"}),
    )
    .await;
    let pop = host
        .find("pairing in popover", |frame| {
            render(frame, "popover") && node(&frame["params"]["root"], "pair-code").is_some()
        })
        .await;
    assert!(!pop.to_string().contains("tether://pair"));
    #[cfg(target_os = "macos")]
    assert_eq!(
        node(&pop["params"]["root"], "pair-qr").unwrap(),
        node(root, "pair-qr").unwrap()
    );
    host.find("countdown", |frame| {
        frame["event"] == "ui.render_patch"
            && frame["params"]["slot"] == "popover"
            && frame["params"]["key"] == "pair-expiry"
    })
    .await;

    host.event("ui.action", json!({"action_id":"back_to_devices"}))
        .await;
    host.find("back to device list", |frame| {
        render(frame, "popover") && node(&frame["params"]["root"], "generate").is_some()
    })
    .await;
    host.event("ui.action", json!({"action_id":"copy_host_id"}))
        .await;
    host.find("copy unabridged host ID", |frame| {
        frame["method"] == "app.clipboard_write" && frame["params"]["text"] == host_id
    })
    .await;

    let pair = json!({"type": "auth.pair", "pair_code": code, "device_id": "pixel", "device_name": "Pixel"});
    phone_send(&mut relay, "conn-1", pair.clone()).await;
    let paired = phone_receive(&mut relay, "conn-1").await;
    assert_eq!(paired["type"], "auth.paired");
    let token = paired["device_token"].as_str().unwrap();
    assert_eq!(hex::decode(token).unwrap().len(), 32);
    let persisted = host
        .find("paired devices persisted", |frame| {
            frame["method"] == "app.secrets_set" && frame["params"]["key"] == "paired_devices"
        })
        .await;
    assert!(persisted["params"]["value"]
        .as_str()
        .unwrap()
        .contains(token));
    phone_send(&mut relay, "other", pair).await;
    let reused = phone_receive(&mut relay, "other").await;
    assert_eq!(reused["type"], "auth.error");
    assert_eq!(reused["code"], "invalid_pair_code");

    phone_send(
        &mut relay,
        "probe",
        json!({
            "type":"auth.probe","device_id":"pixel","device_token":"invalid"
        }),
    )
    .await;
    let rejected = phone_receive(&mut relay, "probe").await;
    assert_eq!(rejected["type"], "auth.error");
    assert_eq!(rejected["code"], "invalid_device_token");
    phone_send(
        &mut relay,
        "probe",
        json!({
            "type":"auth.probe","device_id":"pixel","device_token":token
        }),
    )
    .await;
    assert_eq!(
        phone_receive(&mut relay, "probe").await,
        json!({
            "type":"auth.probe_ok","host_info":paired["host_info"],"runner_ids":["codex","agy"],
            "pending_count":1,"running_count":1,"session_total":3
        })
    );
    phone_send(
        &mut relay,
        "probe",
        json!({
            "type":"rpc.req","id":"probe-list","method":"mobile.list_sessions"
        }),
    )
    .await;
    assert_eq!(
        phone_receive(&mut relay, "probe").await["error"]["code"],
        "unauthorized"
    );

    let mut hello = json!({"type": "auth.hello", "device_id": "pixel", "device_token": token, "since_seq": 0, "capabilities":["bots"]});
    phone_send(&mut relay, "conn-1", hello.clone()).await;
    let accepted = phone_receive(&mut relay, "conn-1").await;
    assert_eq!(accepted["type"], "auth.ok");
    let stream_id = accepted["stream_id"].as_str().unwrap();
    assert_eq!(
        uuid::Uuid::parse_str(stream_id).unwrap().get_version_num(),
        4
    );
    assert_eq!(accepted["host_info"]["host_id"], host_id);
    assert_eq!(accepted["host_info"]["tether_version"], "9.1.2");
    assert_eq!(accepted["snapshot"]["workspaces"][0], json!({"id":"w1"}));
    assert_eq!(accepted["snapshot"]["list_revision"], 1);
    assert_eq!(
        accepted["snapshot"]["sessions"].as_array().unwrap().len(),
        3
    );
    assert_eq!(
        accepted["snapshot"]["workspace_session_totals"],
        json!({"w1":1,"w2":1,"w3":1})
    );
    assert_eq!(accepted["snapshot"]["permission_mode"], "read_only");
    assert_eq!(accepted["snapshot"]["bots"][0]["id"], "mobile");
    assert_eq!(
        accepted["snapshot"]["pending_approvals"][0]["id"],
        "approve"
    );
    assert_eq!(accepted["missed_events"], json!([]));
    host.find("one online phone in popover", |frame| {
        pixel_status(frame, "在线")
    })
    .await;
    host.find("one online phone in settings", |frame| {
        render(frame, "settings_section")
            && node(&frame["params"]["root"], "online-summary")
                .is_some_and(|node| node["value"] == "1 / 1 台设备在线")
    })
    .await;

    phone_send(
        &mut relay,
        "conn-1",
        json!({"type": "rpc.req", "id": "ping", "method": "mobile.ping", "params": {"ts": 123}}),
    )
    .await;
    let ping = phone_receive(&mut relay, "conn-1").await;
    assert_eq!(ping["id"], "ping");
    assert_eq!(ping["result"]["ts"], 123);
    assert!(ping["result"]["host_ts"].as_u64().unwrap() >= 123);

    for (params, expected_count) in [
        (Value::Null, 3),
        (json!({"mode":"full"}), 3),
        (json!({"mode":"compact"}), 2),
    ] {
        phone_send(
            &mut relay,
            "conn-1",
            json!({
                "type":"rpc.req","id":"snapshot","method":"mobile.get_snapshot","params":params
            }),
        )
        .await;
        let snapshot = phone_receive(&mut relay, "conn-1").await["result"].clone();
        assert_eq!(
            snapshot["sessions"].as_array().unwrap().len(),
            expected_count
        );
        assert_eq!(snapshot["session_total"], 3);
        assert_eq!(snapshot["list_revision"], 1);
        assert_eq!(snapshot["host_info"]["host_id"], host_id);
        assert_eq!(snapshot["latest_seq"], accepted["latest_seq"]);
        assert_eq!(snapshot["stream_id"], stream_id);
        assert_eq!(
            snapshot["workspace_activity"]["w1"],
            json!({"pending":1,"running":1,"latest_updated_at_ms":90})
        );
        assert_eq!(
            snapshot["usages"].get("archived").is_some(),
            expected_count == 3
        );
    }

    phone_send(
        &mut relay,
        "conn-1",
        json!({
            "type":"rpc.req","id":"search","method":"mobile.list_sessions",
            "params":{"workspace_id":"w3","filter":"all","query":"ARCHIVES","offset":0,"limit":1}
        }),
    )
    .await;
    let search = phone_receive(&mut relay, "conn-1").await;
    assert_eq!(
        search["result"],
        json!({
            "sessions":[{"id":"archived","workspace_id":"w3","updated_at_ms":70,"usage":{"total":6}}],
            "total":1,"offset":0,"next_offset":1,"has_more":false,"revision":1
        })
    );
    phone_send(
        &mut relay,
        "conn-1",
        json!({
            "type":"rpc.req","id":"invalid-offset","method":"mobile.list_sessions",
            "params":{"offset":i64::from(i32::MAX)+1}
        }),
    )
    .await;
    assert_eq!(
        phone_receive(&mut relay, "conn-1").await["error"]["code"],
        "invalid_params"
    );

    phone_send(
        &mut relay,
        "conn-1",
        json!({
            "type":"rpc.req","id":"timeline","method":"core.list_session_events",
            "params":{"session_id":"s1","before_id":"e2","limit":1}
        }),
    )
    .await;
    assert_eq!(
        phone_receive(&mut relay, "conn-1").await["result"],
        json!({
            "events":[{"id":"e1"}],"has_older":false,"has_newer":true
        })
    );

    phone_send(
        &mut relay,
        "conn-1",
        json!({
            "type": "rpc.req", "id": "create", "method": "core.create_session",
            "params": {"workspace_id": "w1", "runner_id": "codex", "title": "来自手机"}
        }),
    )
    .await;
    let created = phone_receive(&mut relay, "conn-1").await;
    assert_eq!(
        created,
        json!({
            "type": "rpc.res", "id": "create", "ok": true,
            "result": {"id": "s2", "title": "来自手机", "origin": {"type": "bot", "bot_id": "mobile"}}
        })
    );
    phone_send(&mut relay, "conn-1", json!({
        "type": "rpc.req", "id": "missing", "method": "core.get_session", "params": {"session_id": "missing"}
    })).await;
    assert_eq!(
        phone_receive(&mut relay, "conn-1").await,
        json!({
            "type": "rpc.res", "id": "missing", "ok": false,
            "error": {"code": "not_found", "message": "未找到会话"}
        })
    );

    let first = json!({"session":{"id":"s1","workspace_id":"w1","title":"在线修改","status":"running","updated_at_ms":91}});
    host.event("core.session_updated", first.clone()).await;
    let summary = summary_after(&mut relay, "conn-1", "core.session_updated", &first).await;
    let since = summary["seq"].as_u64().unwrap();
    assert_eq!(summary["data"]["list_revision"], 2);
    assert_eq!(
        summary["data"]["workspace_activity"]["w1"]["latest_updated_at_ms"],
        91
    );
    assert!(since > accepted["latest_seq"].as_u64().unwrap());
    relay_send(
        &mut relay,
        json!({"type": "relay.client_disconnected", "conn_id": "conn-1"}),
    )
    .await;
    host.find("offline after disconnect", |frame| {
        pixel_status(frame, "离线")
    })
    .await;
    host.find("unsubscribe after last disconnect", |frame| {
        frame["method"] == "events.subscribe" && frame["params"]["topics"] == json!([])
    })
    .await;
    // 最后一台手机断开后桥接已退订并清空 feed，离线事件将在重连时通过全量快照补齐。
    let missed = json!({"session":{"id":"s1","workspace_id":"w1","title":"离线修改","status":"running","updated_at_ms":92,
        "origin":{"type":"bot","bot_id":"mobile"},"has_bot_prompt":true}});
    host.event("core.session_updated", missed.clone()).await;
    host.send
        .send(json!({"id": "sync", "method": "test.sync", "params": {}}))
        .await
        .unwrap();
    host.find("event processing barrier", |frame| frame["id"] == "sync")
        .await;
    hello["since_seq"] = json!(since);
    hello["snapshot_mode"] = json!("compact");
    hello["stream_id"] = json!(stream_id);
    phone_send(&mut relay, "conn-2", hello.clone()).await;
    let reset = phone_receive(&mut relay, "conn-2").await;
    assert_eq!(reset["type"], "auth.ok");
    let new_stream_id = reset["stream_id"].as_str().unwrap().to_owned();
    assert_ne!(new_stream_id, stream_id);
    assert_eq!(
        uuid::Uuid::parse_str(&new_stream_id)
            .unwrap()
            .get_version_num(),
        4
    );
    assert_eq!(reset["latest_seq"], 0);
    assert_eq!(reset["snapshot"]["list_revision"], 1);
    assert_eq!(reset["snapshot"]["sessions"][0]["title"], "离线修改");
    assert_eq!(reset["snapshot"]["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(reset["missed_events"], json!([]));
    host.find("one online phone after reconnecting", |frame| {
        pixel_status(frame, "在线")
    })
    .await;

    // 仍有连接在线时，新游标（非 0）可按 seq 连续重放 missed_events。
    let first_live = json!({"session":{"id":"s1","workspace_id":"w1","title":"在线续流","status":"running","updated_at_ms":91,
        "origin":{"type":"bot","bot_id":"mobile"},"has_bot_prompt":true}});
    host.event("core.session_updated", first_live.clone()).await;
    let first_summary = summary_after(&mut relay, "conn-2", "core.session_updated", &first_live).await;
    let live_seq = first_summary["seq"].as_u64().unwrap();
    assert!(live_seq > 0);
    hello["stream_id"] = json!(new_stream_id);
    hello["since_seq"] = json!(live_seq);
    host.event("core.session_updated", missed.clone()).await;
    let live_summary = summary_after(&mut relay, "conn-2", "core.session_updated", &missed).await;
    let live_list_rev = live_summary["data"]["list_revision"].as_u64().unwrap();
    assert_eq!(live_list_rev, 3);
    phone_send(&mut relay, "conn-2", hello.clone()).await;
    let resumed = phone_receive(&mut relay, "conn-2").await;
    assert_eq!(resumed["type"], "auth.ok");
    assert_eq!(resumed["stream_id"], new_stream_id);
    assert_eq!(resumed["latest_seq"], live_seq + 2);
    assert_eq!(resumed["snapshot"]["list_revision"], live_list_rev);
    assert_eq!(resumed["snapshot"]["sessions"][0]["title"], "离线修改");
    assert_eq!(resumed["snapshot"]["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(
        resumed["missed_events"],
        json!([
            {"type":"event","seq":live_seq+1,"event":"core.session_updated","data":missed},
            {"type":"event","seq":live_seq+2,"event":"mobile.summary_updated","data":{
                "list_revision":live_list_rev,"session_total":3,
                "workspace_session_totals":resumed["snapshot"]["workspace_session_totals"],
                "workspace_activity":resumed["snapshot"]["workspace_activity"],
            }}
        ])
    );

    let deleted = json!({"session_id":"archived"});
    assert!(resumed["snapshot"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["id"] != "archived"));
    host.event("core.session_deleted", deleted.clone()).await;
    let summary = summary_after(&mut relay, "conn-2", "core.session_deleted", &deleted).await;
    assert_eq!(
        summary["data"],
        json!({
            "list_revision":live_list_rev+1,"session_total":2,"workspace_session_totals":{"w1":1,"w2":1,"w3":0},
            "workspace_activity":{
                "w1":{"pending":1,"running":1,"latest_updated_at_ms":92},
                "w2":{"pending":0,"running":0,"latest_updated_at_ms":80},
                "w3":{"pending":0,"running":0,"latest_updated_at_ms":0},
            }
        })
    );

    let cascade = json!({"workspaces":[{"id":"w1"}],"workspace_groups":[]});
    host.event("core.workspace_changed", cascade.clone()).await;
    let summary = summary_after(&mut relay, "conn-2", "core.workspace_changed", &cascade).await;
    assert_eq!(
        summary["data"],
        json!({
            "list_revision":live_list_rev+2,"session_total":1,"workspace_session_totals":{"w1":1},
            "workspace_activity":{"w1":{"pending":1,"running":1,"latest_updated_at_ms":92}}
        })
    );
    phone_send(
        &mut relay,
        "conn-2",
        json!({
            "type":"rpc.req","id":"after-deletion","method":"mobile.list_sessions","params":{}
        }),
    )
    .await;
    let page = phone_receive(&mut relay, "conn-2").await;
    assert_eq!(page["result"]["revision"], summary["data"]["list_revision"]);
    assert_eq!(page["result"]["total"], 1);
    assert_eq!(page["result"]["sessions"][0]["id"], "s1");

    check_rolling_upgrade(
        &host,
        &mut relay,
        &hello,
        &missed,
        summary["seq"].as_u64().unwrap(),
    )
    .await;

    host.event("ui.action", json!({
        "action_id": "revoke_device:pixel", "slot": "settings_section", "source": "button", "payload": null
    })).await;
    host.find("inline confirmation", |frame| {
        render(frame, "settings_section")
            && node(&frame["params"]["root"], "device:pixel")
                .and_then(|row| node(row, "revoke-question"))
                .is_some_and(|n| n["value"] == "确认吊销 Pixel？")
    })
    .await;
    host.event("ui.action", json!({"action_id":"cancel_revoke"}))
        .await;
    host.find("cancel keeps device", |frame| {
        render(frame, "settings_section")
            && node(&frame["params"]["root"], "device:pixel")
                .is_some_and(|row| node(row, "revoke-question").is_none())
    })
    .await;
    host.event("ui.action", json!({"action_id":"confirm_revoke:pixel"}))
        .await;
    host.event("ui.action", json!({"action_id":"revoke_device:pixel"}))
        .await;
    host.find("ask again", |frame| {
        render(frame, "settings_section")
            && node(&frame["params"]["root"], "revoke-question").is_some()
    })
    .await;
    host.event("ui.action", json!({"action_id":"confirm_revoke:pixel"}))
        .await;
    let persisted = host
        .find("revoked devices persisted", |frame| {
            frame["method"] == "app.secrets_set" && frame["params"]["key"] == "paired_devices"
        })
        .await;
    assert!(!persisted["params"]["value"]
        .as_str()
        .unwrap()
        .contains(token));
    host.find("empty online summary after revocation", |frame| {
        render(frame, "popover") && node(&frame["params"]["root"], "empty").is_some()
    })
    .await;
    host.find("empty paired devices after revocation", |frame| {
        render(frame, "settings_section") && node(&frame["params"]["root"], "empty").is_some()
    })
    .await;
    let revoked = phone_receive(&mut relay, "conn-2").await;
    assert_eq!(revoked["type"], "auth.error");
    assert_eq!(revoked["code"], "invalid_device_token");
    phone_send(
        &mut relay,
        "conn-2",
        json!({"type": "rpc.req", "id": "revoked", "method": "mobile.ping", "params": {"ts": 123}}),
    )
    .await;
    let denied = phone_receive(&mut relay, "conn-2").await;
    assert_eq!(denied["id"], "revoked");
    assert_eq!(denied["error"]["code"], "unauthorized");
    phone_send(&mut relay, "conn-2", hello).await;
    assert_eq!(
        phone_receive(&mut relay, "conn-2").await["type"],
        "auth.error"
    );

    host.event("ui.action", json!({"action_id":"pause_relay"}))
        .await;
    host.find("paused", |frame| {
        render(frame, "popover")
            && node(&frame["params"]["root"], "relay-status")
                .is_some_and(|n| n["value"] == "中继已暂停")
    })
    .await;
    host.event("ui.action", json!({"action_id":"reconnect_relay"}))
        .await;
    let (socket, _) = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    let mut resumed = accept_async(socket).await.unwrap();
    relay_send(
        &mut resumed,
        json!({"type":"relay.host_ready","host_id":host_id}),
    )
    .await;
    host.find("reconnected", |frame| {
        render(frame, "popover")
            && node(&frame["params"]["root"], "relay-status")
                .is_some_and(|n| n["value"] == "中继在线")
    })
    .await;
    host.event("host.shutdown", json!({})).await;
    assert!(timeout(WAIT, child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    timeout(WAIT, host_task).await.unwrap().unwrap();
}

// 同一台手机同时使用两个版本的连接，协议选择必须按连接隔离。
async fn check_rolling_upgrade(
    host: &Host,
    relay: &mut Relay,
    hello: &Value,
    session_event: &Value,
    since: u64,
) {
    let mut legacy = hello.clone();
    legacy.as_object_mut().unwrap().remove("capabilities");
    let mut old_session = session_event["session"].clone();
    old_session["origin"] = json!({"type":"brain","brain_id":"mobile"});
    old_session
        .as_object_mut()
        .unwrap()
        .remove("has_bot_prompt");
    old_session["has_brain_prompt"] = json!(true);
    for (conn, handshake, kind, other, session) in [
        ("old", &legacy, "brain", "bot", &old_session),
        ("conn-2", hello, "bot", "brain", &session_event["session"]),
    ] {
        phone_send(relay, conn, handshake.clone()).await;
        let auth = phone_receive(relay, conn).await;
        assert_eq!(auth["type"], "auth.ok");
        assert_eq!(auth["latest_seq"], since);
        assert_eq!(&auth["missed_events"][0]["data"]["session"], session);
        let mut events = Vec::new();
        let status =
            json!({(format!("{kind}_id")):"mobile","display_name":"手机","state":"connected"});
        let snapshot = plugin_rpc(relay, conn, "mobile.get_snapshot", json!({}), &mut events).await;
        let page = plugin_rpc(
            relay,
            conn,
            "mobile.list_sessions",
            json!({"limit":1}),
            &mut events,
        )
        .await;
        let response = plugin_rpc(
            relay,
            conn,
            &format!("{kind}s.list"),
            json!({}),
            &mut events,
        )
        .await;
        let bots = json!([{"id":"mobile","display_name":"手机"}]);
        assert_eq!(
            response["result"],
            json!({(format!("{kind}s")):bots,"statuses":[status]})
        );
        for data in [&snapshot["result"], &auth["snapshot"]] {
            assert_eq!(data[format!("{kind}s")], bots);
            assert_eq!(data[format!("{kind}_statuses")], json!([status]));
            assert!(data.get(format!("{other}s")).is_none());
            assert!(data.get(format!("{other}_statuses")).is_none());
        }
        for data in [&snapshot["result"], &page["result"], &auth["snapshot"]] {
            let mut row = data["sessions"][0].clone();
            row.as_object_mut().unwrap().remove("usage");
            assert_eq!(&row, session);
        }
    }

    let status = json!({"status":{"bot_id":"mobile","display_name":"手机","state":"disconnected"}});
    let old_status =
        json!({"status":{"brain_id":"mobile","display_name":"手机","state":"disconnected"}});
    for (index, (name, data, old_name, old_data)) in [
        (
            "bots.status_changed",
            &status,
            "brains.status_changed",
            old_status.clone(),
        ),
        (
            "core.session_updated",
            session_event,
            "core.session_updated",
            json!({"session":old_session}),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        host.event(name, data.clone()).await;
        let mut frames = HashMap::new();
        for _ in 0..2 {
            let frame = relay_receive(relay).await;
            assert_eq!(frame["type"], "relay.broadcast");
            assert_eq!(frame["conn_ids"].as_array().unwrap().len(), 1);
            frames.insert(
                frame["conn_ids"][0].as_str().unwrap().to_owned(),
                frame["payload"].clone(),
            );
        }
        let seq = since + index as u64 + 1;
        assert_eq!(
            frames["conn-2"],
            json!({"type":"event","seq":seq,"event":name,"data":data})
        );
        assert_eq!(
            frames["old"],
            json!({"type":"event","seq":seq,"event":old_name,"data":old_data})
        );
    }
    let summary = relay_receive(relay).await;
    assert_eq!(summary["payload"]["event"], "mobile.summary_updated");
    assert_eq!(summary["conn_ids"].as_array().unwrap().len(), 2);
    for (mut handshake, name, data) in [
        (legacy, "brains.status_changed", old_status),
        (hello.clone(), "bots.status_changed", status),
    ] {
        handshake["since_seq"] = json!(since);
        phone_send(relay, "old", handshake).await;
        let replay = phone_receive(relay, "old").await;
        assert_eq!(
            replay["missed_events"][0],
            json!({"type":"event","seq":since+1,"event":name,"data":data})
        );
    }
    relay_send(
        relay,
        json!({"type":"relay.client_disconnected","conn_id":"old"}),
    )
    .await;
}

// 集成环境使用真实 PluginHost、桥接二进制及一个混合插件。模拟中继保留
// conn_id 信封，检查实时事件确实只发给挂载的连接。
async fn plugin_rpc(
    relay: &mut Relay,
    conn: &str,
    method: &str,
    params: Value,
    events: &mut Vec<Value>,
) -> Value {
    phone_send(
        relay,
        conn,
        json!({"type":"rpc.req","id":method,"method":method,"params":params}),
    )
    .await;
    loop {
        let frame = relay_receive(relay).await;
        if frame["payload"]["type"] == "event" {
            events.push(frame);
            continue;
        }
        assert_eq!(frame["conn_id"], conn, "{frame}");
        assert_eq!(frame["payload"]["id"], method, "{frame}");
        return frame["payload"].clone();
    }
}

async fn start_remote_host(root: &std::path::Path) -> (tether_plugins::PluginHost, Relay, String) {
    use std::{fs, sync::Arc};
    use tether_core::{AccessMode, SqliteStore, TetherRuntime};
    use tether_plugins::{
        settings::{MemorySecretStore, PluginSecretStore, PluginSettingsStore},
        PluginHost,
    };
    let plugins = root.join("plugins");
    let bridge = plugins.join("mobile-bridge");
    fs::create_dir_all(&bridge).unwrap();
    fs::write(
        bridge.join("plugin.toml"),
        include_str!("../../../plugins/mobile-bridge/plugin.toml").replace(
            "./tether-mobile-bridge",
            env!("CARGO_BIN_EXE_tether-mobile-bridge"),
        ),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let memory = Arc::new(MemorySecretStore::default());
    memory
        .set(
            "plugin:mobile-bridge:runtime:host_identity",
            r#"{"host_id":"mac-demo","host_key":"local"}"#,
        )
        .unwrap();
    memory
        .set(
            "plugin:mobile-bridge:runtime:paired_devices",
            r#"[{"id":"device","name":"test","token":"local"}]"#,
        )
        .unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let workspace = root.join("workspace");
    fs::create_dir(&workspace).unwrap();
    let ws = runtime
        .add_workspace(&workspace, AccessMode::ReadOnly)
        .unwrap();
    // 真实桌面宿主会响应 bots.list，默认 NoopHostBridge 会让每轮预热都失败。
    struct EmptyBots;
    impl tether_plugins::HostBridge for EmptyBots {
        fn call_bots(&self, _: &str, method: &str, _: Value) -> tether_plugins::BridgeFuture {
            assert_eq!(method, "bots.list");
            Box::pin(async { Ok(json!({"bots":[], "statuses":[]})) })
        }
    }
    let host = PluginHost::discover_in_with_settings_and_bridge(
        runtime,
        [plugins],
        PluginSettingsStore::new(root.join("settings.json"), memory),
        Arc::new(EmptyBots),
    );
    assert!(
        host.discovery_issues().is_empty(),
        "{:?}",
        host.discovery_issues()
    );
    host.save_plugin_settings(
        "mobile-bridge",
        [
            ("lan_enabled".into(), json!(false)),
            (
                "relay_url".into(),
                json!(format!("ws://{}", listener.local_addr().unwrap())),
            ),
        ]
        .into(),
    )
    .unwrap();
    host.start_enabled_plugins().await;
    let (socket, _) = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    let mut relay = accept_async(socket).await.unwrap();
    relay_send(
        &mut relay,
        json!({"type":"relay.host_ready","host_id":"mac-demo"}),
    )
    .await;
    (host, relay, ws.id)
}

#[tokio::test]
async fn remote_surfaces_route_live_views_and_replay_only_summaries() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let plugins = root.join("plugins");
    let demo = plugins.join("demo");
    fs::create_dir_all(&demo).unwrap();
    fs::write(
        demo.join("plugin.toml"),
        r#"
protocol_version=3
id="demo"
version="1"
name="混合插件"
entry="python3 main.py"
slots=["main_view","settings_section","modal"]
[entries.rail]
icon="list"
label="混合插件"
target="main_view"
sidebar_mode="none"
[webview]
entry="index.html"
"#,
    )
    .unwrap();
    fs::write(demo.join("index.html"), "<html>").unwrap();
    fs::write(demo.join("main.py"),r#"
import json,sys
def call(method,**params):
    print(json.dumps(dict(id=1,method=method,params=params)),flush=True)
    for line in sys.stdin:
        f=json.loads(line)
        if f.get('event')=='ui.slot_state' and not f['params']['visible']:
            print(json.dumps(dict(event='app.log',params=dict(level='info',message='hidden'))),flush=True)
        if 'ok' in f:
            assert f['ok'],f
            return f['result']
for line in sys.stdin:
    f=json.loads(line)
    e=f.get('event')
    p=f.get('params',{})
    if e=='host.shutdown': break
    if e=='ui.slot_state':
        if p['visible']:
            call('ui.render',slot=p['slot'],root=dict(kind='text',key='counter',value='before'))
        else:
            call('app.log',level='info',message='hidden')
    if e=='ui.action':
        if p['action_id']=='navigate':
            call('app.navigate',**p['payload'])
            continue
        if p['action_id']=='ask':
            result=call('ui.show_dialog',title='断连取消')
            assert result==dict(submitted=False,values={}),result
            call('app.log',level='info',message='cancelled')
            continue
        assert p['action_id']=='update' and p['source']=='slot'
        call('ui.render_patch',slot=p['slot'],key='counter',node=dict(kind='text',key='counter',value='after'))
        call('ui.set_modal',open=True)
        call('ui.set_status_items',items=[dict(id='status',label='done')])
    if e=='webview.message':
        delivered=call('webview.post_message',payload=p['payload'])['delivered']
        call('app.log',level='info',message='delivered='+str(delivered))
"#).unwrap();
    let (host, mut relay, workspace_id) = start_remote_host(root).await;
    let workspace = root.join("workspace");
    fs::write(workspace.join("ok.gif"), b"GIF89a").unwrap();
    fs::write(root.join("outside.gif"), b"GIF89a").unwrap();
    let big = workspace.join("large.gif");
    fs::write(&big, b"GIF89a").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(big)
        .unwrap()
        .set_len(6 * 1024 * 1024)
        .unwrap();
    let mut events = vec![];
    let denied = plugin_rpc(&mut relay, "a", "plugins.list", json!({}), &mut events).await;
    assert_eq!(denied["error"]["code"], "unauthorized");
    let hello = json!({"type":"auth.hello","device_id":"device","device_token":"local","snapshot_mode":"compact","capabilities":["bots"]});
    for conn in ["a", "b"] {
        phone_send(&mut relay, conn, hello.clone()).await;
        let auth = phone_receive(&mut relay, conn).await;
        assert_eq!(auth["type"], "auth.ok", "{auth}");
        assert_eq!(auth["snapshot"]["plugins"][0]["id"], "demo");
        if conn == "a" {
            // 快速握手可能先于宿主回送启动期的角标更新。逐帧校验，直到在线角标生效。
            let mut seq = auth["latest_seq"].as_u64().unwrap();
            timeout(WAIT, async {
                loop {
                    let badge = relay_receive(&mut relay).await;
                    assert_eq!(badge["type"], "relay.broadcast");
                    assert_eq!(badge["conn_ids"], json!(["a"]));
                    assert_eq!(badge["payload"]["event"], "plugins.changed");
                    seq += 1;
                    assert_eq!(badge["payload"]["seq"], seq);
                    let plugin = &badge["payload"]["data"]["plugin"];
                    assert_eq!(plugin["id"], "mobile-bridge");
                    if plugin["header_badges"]["mobile_status"]["tooltip"]
                        == "手机远控 · 1 台设备在线"
                    {
                        break;
                    }
                }
            })
            .await
            .expect("未收到首台设备在线角标");
        }
    }
    let rpc = async |relay: &mut Relay, events: &mut Vec<Value>, method: &str, params: Value| {
        let reply = plugin_rpc(relay, "a", method, params, events).await;
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    };
    let summary = rpc(&mut relay, &mut events, "plugins.list", json!({})).await;
    assert_eq!(summary["plugins"].as_array().unwrap().len(), 2);
    for (payload, expected) in [
        (
            json!({"view":"plugin"}),
            json!({"view":"plugin:demo","plugin_id":"demo","session_id":null}),
        ),
        (
            json!({"view":"bot_web"}),
            json!({"view":"bot_web","plugin_id":null,"session_id":null}),
        ),
        (
            json!({"view":"command","session_id":"s1"}),
            json!({"view":"command","plugin_id":null,"session_id":"s1"}),
        ),
    ] {
        rpc(
            &mut relay,
            &mut events,
            "plugins.dispatch_action",
            json!({"plugin_id":"demo","action_id":"navigate","payload":payload,"surface_id":"b:2"}),
        )
        .await;
        let params = surface_event(&mut relay, &mut events, "navigate").await;
        assert_eq!(params, expected);
    }
    let mount =
        json!({"plugin_id":"demo","slot":"settings_section","visible":true,"surface_id":"b"});
    let result = rpc(&mut relay, &mut events, "plugins.set_slot_visible", mount).await;
    assert_eq!(result["merged_visible"], true);
    if events.is_empty() {
        events.push(relay_receive(&mut relay).await);
    }
    assert_eq!(events[0]["payload"]["event"], "plugins.view_updated");
    assert_eq!(events[0]["payload"]["data"]["root"]["value"], "before");
    let views = rpc(
        &mut relay,
        &mut events,
        "plugins.get_views",
        json!({"plugin_id":"demo","slots":["settings_section"]}),
    )
    .await;
    assert_eq!(views["views"]["settings_section"]["value"], "before");
    let web = json!({"plugin_id":"demo","surface_id":"b"});
    rpc(
        &mut relay,
        &mut events,
        "plugins.webview_activate",
        web.clone(),
    )
    .await;
    let init = rpc(
        &mut relay,
        &mut events,
        "plugins.webview_init",
        json!({"plugin_id":"demo"}),
    )
    .await;
    assert_eq!(init["plugin_id"], "demo");
    let asset = rpc(
        &mut relay,
        &mut events,
        "plugins.read_asset",
        json!({"plugin_id":"demo","path":"index.html"}),
    )
    .await;
    assert_eq!(
        asset,
        json!({"mime_type":"text/html","data_base64":"PGh0bWw+"})
    );
    rpc(&mut relay,&mut events,"plugins.webview_rpc",json!({"plugin_id":"demo","surface_id":"b","method":"events.subscribe","params":{"topics":["runners"]}})).await;
    host.push_runners_updated(vec![]);
    // 一次 runner 变化同时产生可重放的核心事件和定向的 WebView 事件。
    while events.len() < 3 {
        events.push(relay_receive(&mut relay).await);
    }
    let core = events
        .iter()
        .find(|f| f["payload"]["event"] == "core.runners_updated")
        .unwrap();
    let since = core["payload"]["seq"].as_u64().unwrap();
    rpc(
        &mut relay,
        &mut events,
        "plugins.webview_rpc",
        json!({"plugin_id":"demo","method":"webview.post_message","params":{"payload":"hello"}}),
    )
    .await;
    while events.len() < 4 {
        events.push(relay_receive(&mut relay).await);
    }
    rpc(
        &mut relay,
        &mut events,
        "plugins.dispatch_action",
        json!({"plugin_id":"demo","slot":"settings_section","action_id":"update"}),
    )
    .await;
    while events.len() < 7 {
        events.push(relay_receive(&mut relay).await);
    }
    for frame in &events {
        let e = &frame["payload"];
        match e["event"].as_str().unwrap() {
            "plugins.changed" | "core.runners_updated" => {
                assert_eq!(frame["conn_ids"].as_array().unwrap().len(), 2);
                assert!(e["seq"].as_u64().unwrap() > 0);
            }
            "plugins.webview_event" | "plugins.surface_event" => {
                assert_eq!(frame["conn_id"], "a");
                assert!(e["data"].get("surface_id").is_none());
                assert_eq!(e["seq"], 0);
            }
            _ => {
                assert_eq!(frame["conn_ids"], json!(["a"]));
                assert_eq!(e["seq"], 0);
            }
        }
    }
    assert!(events
        .iter()
        .any(|f| f["payload"]["data"]["event"] == "core.runners_updated"));
    assert!(events
        .iter()
        .any(|f| f["payload"]["data"]["params"]["payload"] == "hello"));
    assert!(events
        .iter()
        .any(|f| f["payload"]["event"] == "plugins.view_patched"
            && f["payload"]["data"]["node"]["value"] == "after"));
    assert!(events
        .iter()
        .any(|f| f["payload"]["event"] == "plugins.surface_event"
            && f["payload"]["data"]["kind"] == "modal"));
    let full = rpc(&mut relay, &mut events, "mobile.get_snapshot", json!({})).await;
    assert_eq!(full["latest_seq"], since + 1);
    assert_eq!(full["plugins"][0]["status_items"][0]["label"], "done");
    rpc(
        &mut relay,
        &mut events,
        "plugins.set_context",
        json!({"active_workspace_id":workspace_id}),
    )
    .await;
    let image = rpc(
        &mut relay,
        &mut events,
        "plugins.read_local_image",
        json!({"plugin_id":"demo","path":"ok.gif"}),
    )
    .await;
    assert_eq!(image["mime_type"], "image/gif");
    for (path, error) in [
        ("../outside.gif", "forbidden"),
        ("large.gif", "payload_too_large"),
    ] {
        let result = plugin_rpc(
            &mut relay,
            "a",
            "plugins.read_local_image",
            json!({"plugin_id":"demo","path":path}),
            &mut events,
        )
        .await;
        assert_eq!(result["error"]["code"], error);
    }
    rpc(&mut relay, &mut events, "mobile.ping", json!({"ts":1})).await;
    rpc(
        &mut relay,
        &mut events,
        "plugins.dispatch_action",
        json!({"plugin_id":"demo","action_id":"ask"}),
    )
    .await;
    let dialog = surface_event(&mut relay, &mut events, "dialog").await;
    assert_eq!(dialog["dialog"]["title"], "断连取消");
    relay_send(
        &mut relay,
        json!({"type":"relay.client_disconnected","conn_id":"a"}),
    )
    .await;
    let wait_log = async |text: &str| {
        timeout(WAIT, async {
            while !host
                .snapshot("demo")
                .unwrap()
                .logs
                .iter()
                .any(|log| log.message == text)
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    };
    wait_log("cancelled").await;
    wait_log("hidden").await;
    host.call_webview_rpc(
        "demo",
        "webview.post_message",
        json!({"payload":"disconnect"}),
    )
    .await
    .unwrap();
    wait_log("delivered=False").await;
    let mut resume = hello;
    resume["since_seq"] = json!(since);
    resume["stream_id"] = full["stream_id"].clone();
    phone_send(&mut relay, "c", resume).await;
    let recovered = phone_receive(&mut relay, "c").await;
    assert_eq!(recovered["missed_events"].as_array().unwrap().len(), 1);
    assert_eq!(recovered["missed_events"][0]["event"], "plugins.changed");
    assert_eq!(recovered["missed_events"][0]["seq"], since + 1);
    assert!(host.stop_all().await.is_empty());
}

async fn surface_event(relay: &mut Relay, events: &mut Vec<Value>, kind: &str) -> Value {
    timeout(WAIT, async {
        loop {
            if let Some(i) = events.iter().position(|f| {
                f["payload"]["event"] == "plugins.surface_event"
                    && f["payload"]["data"]["kind"] == kind
            }) {
                let frame = events.remove(i);
                assert_eq!(frame["type"], "relay.forward");
                assert_eq!(frame["conn_id"], "a", "{frame}");
                assert_eq!(frame["payload"]["seq"], 0);
                assert!(frame["payload"]["data"].get("surface_id").is_none());
                return frame["payload"]["data"]["params"].clone();
            }
            events.push(relay_receive(relay).await);
        }
    })
    .await
    .unwrap_or_else(|_| panic!("未收到 {kind} 事件"))
}

#[tokio::test]
async fn real_header_action_toggles_before_mount_and_task_dialog_round_trips() {
    use std::{fs, path::Path};
    let tmp = tempfile::tempdir().unwrap();
    let fixture = tmp.path().join("plugins/review-fixture");
    fs::create_dir_all(&fixture).unwrap();
    fs::write(
        fixture.join("plugin.toml"),
        r#"
protocol_version=3
id="review-fixture"
name="变更测试"
version="1"
entry="python3 -B main.py"
slots=["right_panel"]
[[entries.header_actions]]
id="toggle_diff"
label="变更"
icon="file-diff"
mode="action"
"#,
    )
    .unwrap();
    fs::write(fixture.join("main.py"),r#"
import json,sys
for line in sys.stdin:
    f=json.loads(line)
    if f.get("event")=="host.shutdown": break
    if f.get("event")=="ui.action":
        print(json.dumps(dict(id=1,method="app.get_state",params={})),flush=True)
    if f.get("id")==1:
        panel=f["result"]["right_panel"]
        opened=panel.get("open") and panel.get("plugin_id")=="review-fixture"
        print(json.dumps(dict(id=2,method="ui.set_right_panel",params=dict(open=not opened))),flush=True)
"#).unwrap();
    let dst = tmp.path().join("plugins/task-board");
    fs::create_dir_all(&dst).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/task-board");
    for file in ["plugin.toml", "main.py"] {
        fs::copy(src.join(file), dst.join(file)).unwrap();
    }
    let (host, mut relay, workspace_id) = start_remote_host(tmp.path()).await;
    host.push_app_state(tether_plugins::PluginAppState {
        active_view: Some("command".into()),
        active_workspace_id: Some(workspace_id),
        ..Default::default()
    });
    let hello = json!({"type":"auth.hello","device_id":"device","device_token":"local"});
    for conn in ["b", "a"] {
        phone_send(&mut relay, conn, hello.clone()).await;
        loop {
            let f = relay_receive(&mut relay).await;
            if f["payload"]["type"] == "event" {
                continue;
            }
            assert_eq!(f["payload"]["type"], "auth.ok");
            break;
        }
    }
    let mut events = vec![];
    for open in [true, false] {
        let result=plugin_rpc(&mut relay,"a","plugins.dispatch_action",json!({
            "plugin_id":"review-fixture","action_id":"toggle_diff","source":"header_action","surface_id":"b:1"
        }),&mut events).await;
        assert_eq!(result["ok"], true, "{result}");
        let panel = surface_event(&mut relay, &mut events, "right_panel").await;
        assert_eq!(panel["open"], open);
    }
    let result = plugin_rpc(
        &mut relay,
        "a",
        "plugins.dispatch_action",
        json!({"plugin_id":"task-board","action_id":"new_task"}),
        &mut events,
    )
    .await;
    assert_eq!(result["ok"], true, "{result}");
    let dialog = surface_event(&mut relay, &mut events, "dialog").await;
    assert_eq!(dialog["dialog"]["title"], "新建待办");
    let params = json!({"request_id":dialog["request_id"],"submitted":true,"values":{"content":"手机创建的任务"},"surface_id":"a:2"});
    let wrong = plugin_rpc(
        &mut relay,
        "b",
        "plugins.respond_dialog",
        params.clone(),
        &mut events,
    )
    .await;
    assert_eq!(wrong["error"]["code"], "not_found");
    let reply = plugin_rpc(
        &mut relay,
        "a",
        "plugins.respond_dialog",
        params,
        &mut events,
    )
    .await;
    assert_eq!(reply["result"]["ok"], true);
    let toast = surface_event(&mut relay, &mut events, "toast").await;
    assert_eq!(toast["message"], "已添加到「待办」");
    assert!(host.stop_all().await.is_empty());
}
