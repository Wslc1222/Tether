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
                    "core.list_pending_questions" | "core.all_session_usages" => json!({}),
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

fn badge(frame: &Value, count: u64) -> bool {
    (frame["event"] == "ui.set_badge" || frame["method"] == "ui.set_badge")
        && frame["params"]["target"] == "rail"
        && frame["params"]["count"] == count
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
            "workspaces": [{"id": "w1"}], "workspace_groups": [], "runners": [{"id": "codex"}],
            "accounts": [], "sessions": [{"id": "s1", "workspace_id": "w1", "title": "初始会话"}]
        }
    })).await;
    host.event(
        "ui.slot_state",
        json!({"slot": "right_panel", "visible": true}),
    )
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
    host.find("online right panel", |frame| {
        frame["event"] == "ui.render"
            && frame["params"]["slot"] == "right_panel"
            && node(&frame["params"]["root"], "connection")
                .is_some_and(|n| n["items"][0]["value"] == "在线")
    })
    .await;

    host.event("ui.action", json!({
        "action_id": "generate_pair_code", "slot": "right_panel", "source": "button", "payload": null
    })).await;
    let panel = host
        .find("pairing link", |frame| {
            node(&frame["params"]["root"], "pair-link").is_some()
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

    let mut hello =
        json!({"type": "auth.hello", "device_id": "pixel", "device_token": token, "since_seq": 0});
    phone_send(&mut relay, "conn-1", hello.clone()).await;
    let accepted = phone_receive(&mut relay, "conn-1").await;
    assert_eq!(accepted["type"], "auth.ok");
    assert_eq!(accepted["host_info"]["host_id"], host_id);
    assert_eq!(accepted["host_info"]["tether_version"], "9.1.2");
    assert_eq!(accepted["snapshot"]["workspaces"], json!([{"id": "w1"}]));
    assert_eq!(accepted["snapshot"]["permission_mode"], "read_only");
    assert_eq!(accepted["snapshot"]["brains"][0]["id"], "mobile");
    assert_eq!(
        accepted["snapshot"]["pending_approvals"][0]["id"],
        "approve"
    );
    assert_eq!(accepted["missed_events"], json!([]));
    host.find("one online phone badge", |frame| badge(frame, 1))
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

    let first = json!({"session": {"id": "s1", "title": "在线修改"}});
    host.event("core.session_updated", first.clone()).await;
    let live = relay_receive(&mut relay).await;
    if live["type"] == "relay.broadcast" {
        assert_eq!(live["conn_ids"], json!(["conn-1"]));
    } else {
        assert_eq!(live["type"], "relay.forward");
        assert_eq!(live["conn_id"], "conn-1");
    }
    assert_eq!(live["payload"]["event"], "core.session_updated");
    assert_eq!(live["payload"]["data"], first);
    let since = live["payload"]["seq"].as_u64().unwrap();
    assert!(since > accepted["latest_seq"].as_u64().unwrap());
    relay_send(
        &mut relay,
        json!({"type": "relay.client_disconnected", "conn_id": "conn-1"}),
    )
    .await;
    host.find("empty online badge after disconnect", |frame| {
        badge(frame, 0)
    })
    .await;
    let missed = json!({"session": {"id": "s1", "title": "离线修改"}});
    host.event("core.session_updated", missed.clone()).await;
    host.send
        .send(json!({"id": "sync", "method": "test.sync", "params": {}}))
        .await
        .unwrap();
    host.find("event processing barrier", |frame| frame["id"] == "sync")
        .await;
    hello["since_seq"] = json!(since);
    phone_send(&mut relay, "conn-2", hello.clone()).await;
    let resumed = phone_receive(&mut relay, "conn-2").await;
    assert_eq!(resumed["type"], "auth.ok");
    assert_eq!(resumed["latest_seq"], since + 1);
    assert_eq!(resumed["snapshot"]["sessions"][0]["title"], "离线修改");
    assert_eq!(
        resumed["missed_events"],
        json!([{
            "type": "event", "seq": since + 1, "event": "core.session_updated", "data": missed
        }])
    );
    host.find("one online phone after resuming", |frame| badge(frame, 1))
        .await;

    host.event("ui.action", json!({
        "action_id": "revoke_device:pixel", "slot": "right_panel", "source": "button", "payload": null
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
    host.find("empty online badge after revocation", |frame| {
        badge(frame, 0)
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
