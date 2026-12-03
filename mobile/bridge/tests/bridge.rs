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
    loop {
        let to_plugin = tokio::select! {
            event = events.recv() => {
                let Some(event) = event else { break };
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
                    "app.secrets_get" => {
                        json!({"value": secrets.get(params["key"].as_str().unwrap())})
                    }
                    "app.secrets_set" => {
                        secrets.insert(params["key"].as_str().unwrap().to_owned(), params["value"].clone());
                        json!({"ok": true})
                    }
                    "brains.list" => json!({"brains": [{"id": "mobile", "display_name": "手机"}], "statuses": []}),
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
    if root["key"] == key {
        return Some(root);
    }
    root["children"]
        .as_array()?
        .iter()
        .find_map(|child| node(child, key))
}

fn render(frame: &Value, slot: &str) -> bool {
    frame["event"] == "ui.render" && frame["params"]["slot"] == slot
}

fn online_summary(frame: &Value, summary: &str) -> bool {
    render(frame, "popover")
        && node(&frame["params"]["root"], "online-summary")
            .is_some_and(|node| node["value"] == summary)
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
        "settings": {"relay_url": relay_url, "host_name": "开发 Mac", "relay_access_token": "a b?c", "auto_connect": true},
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
            && node(&frame["params"]["root"], "connection")
                .is_some_and(|n| n["items"][0]["value"] == "中继在线")
    })
    .await;

    host.event("ui.action", json!({
        "action_id": "mobile_status", "slot": "popover", "source": "header_action", "payload": null
    })).await;
    let popover = host
        .find("popover after header action", |frame| {
            online_summary(frame, "暂无在线手机")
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
    assert_eq!(navigate["params"], json!({"view": "settings"}));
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
    let link = node(&panel["params"]["root"], "pair-link").unwrap();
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
            frame["event"] == "app.clipboard_write"
        })
        .await;
    assert_eq!(copied["params"]["text"], link.as_str());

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

    let mut hello =
        json!({"type": "auth.hello", "device_id": "pixel", "device_token": token, "since_seq": 0});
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
    assert_eq!(accepted["snapshot"]["brains"][0]["id"], "mobile");
    assert_eq!(
        accepted["snapshot"]["pending_approvals"][0]["id"],
        "approve"
    );
    assert_eq!(accepted["missed_events"], json!([]));
    host.find("one online phone in popover", |frame| {
        online_summary(frame, "1 台手机在线 · Pixel")
    })
    .await;
    host.find("one online phone in settings", |frame| {
        render(frame, "settings_section")
            && node(&frame["params"]["root"], "connection")
                .is_some_and(|node| node["items"][2]["value"] == "1")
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
            "result": {"id": "s2", "title": "来自手机", "origin": {"type": "brain", "brain_id": "mobile"}}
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
    host.find("empty online summary after disconnect", |frame| {
        online_summary(frame, "暂无在线手机")
    })
    .await;
    let missed = json!({"session":{"id":"s1","workspace_id":"w1","title":"离线修改","status":"running","updated_at_ms":92}});
    host.event("core.session_updated", missed.clone()).await;
    host.send
        .send(json!({"id": "sync", "method": "test.sync", "params": {}}))
        .await
        .unwrap();
    host.find("event processing barrier", |frame| frame["id"] == "sync")
        .await;
    hello["since_seq"] = json!(since);
    hello["snapshot_mode"] = json!("compact");
    let mut old_hello = hello.clone();
    old_hello["stream_id"] = json!(uuid::Uuid::new_v4().to_string());
    phone_send(&mut relay, "conn-2", old_hello).await;
    let reset = phone_receive(&mut relay, "conn-2").await;
    assert_eq!(reset["type"], "auth.ok");
    assert_eq!(reset["stream_id"], stream_id);
    assert_eq!(reset["latest_seq"], since + 2);
    assert_eq!(reset["snapshot"]["sessions"][0]["title"], "离线修改");
    assert_eq!(reset["missed_events"], json!([]));

    hello["stream_id"] = json!(stream_id);
    phone_send(&mut relay, "conn-2", hello.clone()).await;
    let resumed = phone_receive(&mut relay, "conn-2").await;
    assert_eq!(resumed["type"], "auth.ok");
    assert_eq!(resumed["stream_id"], stream_id);
    assert_eq!(resumed["latest_seq"], since + 2);
    assert_eq!(resumed["snapshot"]["list_revision"], 3);
    assert_eq!(resumed["snapshot"]["sessions"][0]["title"], "离线修改");
    assert_eq!(resumed["snapshot"]["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(
        resumed["missed_events"],
        json!([
            {"type":"event","seq":since+1,"event":"core.session_updated","data":missed},
            {"type":"event","seq":since+2,"event":"mobile.summary_updated","data":{
                "list_revision":3,"session_total":3,
                "workspace_session_totals":resumed["snapshot"]["workspace_session_totals"],
                "workspace_activity":resumed["snapshot"]["workspace_activity"],
            }}
        ])
    );
    host.find("one online phone after resuming", |frame| {
        online_summary(frame, "1 台手机在线 · Pixel")
    })
    .await;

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
            "list_revision":4,"session_total":2,"workspace_session_totals":{"w1":1,"w2":1,"w3":0},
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
            "list_revision":5,"session_total":1,"workspace_session_totals":{"w1":1},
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

    host.event("ui.action", json!({
        "action_id": "revoke_device:pixel", "slot": "settings_section", "source": "button", "payload": null
    })).await;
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
        online_summary(frame, "暂无在线手机")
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

    host.event("host.shutdown", json!({})).await;
    assert!(timeout(WAIT, child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    timeout(WAIT, host_task).await.unwrap().unwrap();
}
