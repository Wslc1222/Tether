use super::*;
use axum::{body::Bytes, http::HeaderMap, routing::post, Json};
use base64::{engine::general_purpose::STANDARD, Engine};
use hmac::{Hmac, Mac};
use tether_core::bot_tools::{BotEvent, PublishedBotEvent};
use tokio::time::timeout;

pub(crate) fn runtime() -> Arc<TetherRuntime> {
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    runtime.bot_tools.replace_events_for_instance(
        "probe",
        1,
        vec![BotEvent {
            name: "done".into(),
            description: "完成".into(),
            targets: vec![ToolTarget::Bots],
            input_schema: Arc::new(
                serde_json::from_value(
                    json!({"type":"object","properties":{"tag":{"type":"string"}}}),
                )
                .unwrap(),
            ),
            payload_schema: Arc::new(serde_json::from_value(json!({"type":"object"})).unwrap()),
        }],
    );
    runtime
}
fn options(store: Arc<SubscriptionStore>, revoked: Arc<AtomicBool>) -> McpServerOptions {
    let mut options = McpServerOptions::new("test", 0);
    options.subscriptions = Some(store);
    options.bearer_validator = Some(BearerValidator {
        validate: Arc::new(|token| {
            matches!(token, "one" | "two").then(|| SubscriptionPrincipal {
                bot_id: "test".into(),
                principal_id: crate::mcp_events::hash(token),
            })
        }),
        challenge: HeaderValue::from_static("Bearer"),
    });
    options.principal_validator = Arc::new(move |p| {
        p.principal_id != crate::mcp_events::hash("one") || !revoked.load(Ordering::SeqCst)
    });
    options
}
#[tokio::test]
async fn capabilities_are_bound_to_authenticated_bot_requests() {
    let temp = tempfile::tempdir().unwrap();
    let store = SubscriptionStore::new(
        temp.path().join("events.json"),
        Arc::new(MemorySecretStore::default()),
    );
    for (target, auth) in [
        (ToolTarget::Bots, true),
        (ToolTarget::Bots, false),
        (ToolTarget::Runners, true),
    ] {
        let enabled = auth && target == ToolTarget::Bots;
        let mut opts = options(store.clone(), Arc::default()).with_target(target);
        if !auth {
            opts.bearer_validator = None;
        }
        let server = McpServer::start(runtime(), opts).await.unwrap();
        let mut client = TestClient::new(server.endpoint(), auth.then_some("one"));
        if auth {
            assert_eq!(
                TestClient::new(server.endpoint(), Some("bad"))
                    .initialization()
                    .send()
                    .await
                    .unwrap()
                    .status(),
                401
            );
        }
        for (version, method, params) in [
            (
                "2025-03-26",
                "initialize",
                json!({"protocolVersion":"2025-03-26","clientInfo":{"name":"app","version":"1"},"capabilities":{}}),
            ),
            (
                "2026-07-28",
                "server/discover",
                json!({"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"app","version":"1"},"io.modelcontextprotocol/clientCapabilities":{}}}),
            ),
        ] {
            let mut req = client
                .http
                .post(server.endpoint())
                .header("Accept", "application/json, text/event-stream")
                .header("Mcp-Method", method)
                .header("MCP-Protocol-Version", version);
            if auth {
                req = req.bearer_auth("one");
            }
            let response = req
                .json(&json!({"jsonrpc":"2.0","method":method,"id":1,"params":params}))
                .send()
                .await
                .unwrap();
            let value = rpc_message(response).await;
            let caps = &value["result"]["capabilities"];
            assert!(
                caps["tools"].is_object() && caps["resources"].is_object(),
                "{value}"
            );
            assert_eq!(
                caps.get("events"),
                enabled.then_some(json!({})).as_ref(),
                "{value}"
            );
        }
        client.initialize().await;
        let reply = client
            .rpc_envelope("events/list", json!({"cursor":null}))
            .await;
        if enabled {
            assert_eq!(
                reply["result"]["events"][0]["name"], "probe.done",
                "{reply}"
            );
        } else {
            assert!(reply["error"].is_object(), "{reply}");
        }
        server.shutdown().await.unwrap();
    }
}
pub(crate) fn emit(runtime: &TetherRuntime, id: &str, tag: &str) {
    runtime.bot_tools.publish_event(PublishedBotEvent {
        event_id: id.into(),
        name: "probe.done".into(),
        timestamp_ms: 1798084800000,
        targets: vec![ToolTarget::Bots],
        data: serde_json::from_value(json!({"tag":tag})).unwrap(),
    });
}
fn verify(headers: &HeaderMap, bytes: &Bytes, keys: &[u8]) {
    let signatures: Vec<_> = headers["webhook-signature"]
        .to_str()
        .unwrap()
        .split(' ')
        .collect();
    assert_eq!(signatures.len(), keys.len());
    for (key, signature) in keys.iter().zip(signatures) {
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&[*key; 32]).unwrap();
        mac.update(
            format!(
                "{}.{}.",
                headers["webhook-id"].to_str().unwrap(),
                headers["webhook-timestamp"].to_str().unwrap()
            )
            .as_bytes(),
        );
        mac.update(bytes);
        mac.verify_slice(
            &STANDARD
                .decode(signature.strip_prefix("v1,").unwrap())
                .unwrap(),
        )
        .unwrap();
    }
}
#[tokio::test]
async fn webhook_lifecycle() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("events.json");
    let secrets = Arc::new(MemorySecretStore::default());
    let runtime = runtime();
    let revoked = Arc::new(AtomicBool::new(false));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = format!("http://{}", listener.local_addr().unwrap());
    let (tx, mut rx) = async_mpsc::channel(16);
    let gate = Arc::new(tokio::sync::Notify::new());
    let wait = gate.clone();
    let retry = Arc::new(AtomicU64::new(0));
    let verification = Arc::new(AtomicU64::new(0));
    let counts = verification.clone();
    let handler = move |headers: HeaderMap, bytes: Bytes| {
        let (tx, wait, retry, counts) = (tx.clone(), wait.clone(), retry.clone(), counts.clone());
        async move {
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            if value["type"] == "verification" {
                let count = counts.fetch_add(1, Ordering::SeqCst);
                let key = match count {
                    0 => 1,
                    1 => 2,
                    _ => 3,
                };
                verify(&headers, &bytes, &[key]);
                let challenge = if count == 1 {
                    Value::Null
                } else {
                    value["challenge"].clone()
                };
                return Json(json!({"challenge":challenge})).into_response();
            }
            tx.send((headers, bytes)).await.unwrap();
            match value["eventId"].as_str().unwrap() {
                "gone" => {
                    wait.notified().await;
                    StatusCode::GONE.into_response()
                }
                "large" => StatusCode::PAYLOAD_TOO_LARGE.into_response(),
                "retry" if retry.fetch_add(1, Ordering::SeqCst) == 0 => {
                    (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "2")]).into_response()
                }
                "cancel" => {
                    wait.notified().await;
                    StatusCode::INTERNAL_SERVER_ERROR.into_response()
                }
                _ => StatusCode::OK.into_response(),
            }
        }
    };
    let router = Router::new().route("/", post(handler));
    let callback = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let start = || {
        let store = SubscriptionStore::new(path.clone(), secrets.clone());
        store.test_receiver.set(local.parse().unwrap()).unwrap();
        McpServer::start(runtime.clone(), options(store, revoked.clone()))
    };
    let server = start().await.unwrap();
    let mut client = TestClient::new(server.endpoint(), Some("one"));
    client.initialize().await;
    let params = |key: u8| json!({"name":"probe.done","ttlMs":null,"arguments":{"tag":"yes"},"delivery":{"url":"https://foo.example/private?token=hidden","mode":"webhook","secret":format!("whsec_{}",STANDARD.encode([key;32]))}});
    let mut bad = params(1);
    bad["delivery"]["url"] = json!("https://127.0.0.1");
    let err = client.rpc_envelope("events/subscribe", bad).await;
    assert_eq!(err["error"]["code"], -32015, "{err}");
    assert_eq!(err["error"]["data"]["reason"], "invalid_url");
    let mut bad = params(1);
    bad["arguments"]["tag"] = json!(1);
    assert_eq!(
        client.rpc_envelope("events/subscribe", bad).await["error"]["code"],
        -32602
    );
    // 回调已通过但元数据无法落盘时，RPC 必须失败。重试仍可使用验证缓存。
    std::fs::create_dir(&path).unwrap();
    let failed = client.rpc_envelope("events/subscribe", params(1)).await;
    assert_eq!(failed["error"]["code"], -32603);
    std::fs::remove_dir(&path).unwrap();
    let sub = client.rpc("events/subscribe", params(1)).await;
    assert!(sub["refreshBefore"].as_str().unwrap().ends_with('Z'));
    assert_eq!(
        client.rpc("events/subscribe", params(1)).await["id"],
        sub["id"]
    );
    assert_eq!(verification.load(Ordering::SeqCst), 1);
    let failure = client.rpc_envelope("events/subscribe", params(2)).await;
    assert_eq!(failure["error"]["data"]["reason"], "challenge_failed");
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("hidden") && !text.contains("whsec_") && !text.contains("https://"));
    // 第二条订阅丢失元数据，孤儿凭据和无对应凭据的记录在重启时一起清理。
    let mut extra = params(1);
    extra["arguments"]["tag"] = json!("other");
    client.rpc("events/subscribe", extra).await;
    server.shutdown().await.unwrap();
    let mut disk: Value = serde_json::from_str(&text).unwrap();
    let mut missing = disk[sub["id"].as_str().unwrap()].clone();
    missing["id"] = json!("sub_missing");
    disk["sub_missing"] = missing;
    std::fs::write(&path, disk.to_string()).unwrap();
    let server = start().await.unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    let mut client = TestClient::new(server.endpoint(), Some("one"));
    client.initialize().await;
    let mut other = TestClient::new(server.endpoint(), Some("two"));
    other.initialize().await;
    other.rpc("events/unsubscribe", params(1)).await;
    let mut audit = runtime.bot_tools.subscribe_audit();
    emit(&runtime, "skip", "no");
    emit(&runtime, "huge", &"x".repeat(262144));
    emit(&runtime, "gone", "yes");
    let (headers, body) = timeout(WAIT, rx.recv()).await.unwrap().unwrap();
    assert_eq!(headers["webhook-id"], "gone");
    assert_eq!(
        headers["x-mcp-subscription-id"],
        sub["id"].as_str().unwrap()
    );
    verify(&headers, &body, &[1]);
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({"name":"probe.done","eventId":"gone","data":{"tag":"yes"},"timestamp":"2026-12-24T04:00:00Z","cursor":null})
    );
    assert_eq!(
        client.rpc("events/subscribe", params(3)).await["id"],
        sub["id"]
    );
    gate.notify_one();
    emit(&runtime, "large", "yes");
    let (headers, body) = timeout(WAIT, rx.recv()).await.unwrap().unwrap();
    verify(&headers, &body, &[3, 1]);
    let start_time = Instant::now();
    emit(&runtime, "retry", "yes");
    let (h1, b1) = timeout(WAIT, rx.recv()).await.unwrap().unwrap();
    let (h2, b2) = timeout(WAIT, rx.recv()).await.unwrap().unwrap();
    assert!(start_time.elapsed() >= Duration::from_secs(2));
    assert_eq!(h1["webhook-id"], "retry");
    assert_eq!(h2["webhook-id"], "retry");
    assert_eq!(b1, b2);
    verify(&h2, &b2, &[3, 1]);
    let second = other.rpc("events/subscribe", params(3)).await;
    assert_ne!(second["id"], sub["id"]);
    revoked.store(true, Ordering::SeqCst);
    emit(&runtime, "cancel", "yes");
    let (h, _) = timeout(WAIT, rx.recv()).await.unwrap().unwrap();
    assert_eq!(h["x-mcp-subscription-id"], second["id"].as_str().unwrap());
    timeout(WAIT, async {
        loop {
            if std::fs::read_to_string(&path)
                .unwrap()
                .matches("principal_id")
                .count()
                == 1
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    server.shutdown().await.unwrap();
    gate.notify_one();
    assert!(timeout(Duration::from_millis(1200), rx.recv())
        .await
        .is_err());
    let server = start().await.unwrap();
    let mut other = TestClient::new(server.endpoint(), Some("two"));
    other.initialize().await;
    for _ in 0..2 {
        assert_eq!(other.rpc("events/unsubscribe", params(3)).await, json!({}));
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), "{}");
    let mut summaries = Vec::new();
    while let Ok(entry) = audit.try_recv() {
        summaries.push(entry.summary);
    }
    assert!(summaries.iter().any(|s| s == "消息超限"));
    assert!(summaries.iter().any(|s| s == "参数未匹配"));
    assert!(!summaries.join("").contains("hidden"));
    server.shutdown().await.unwrap();
    callback.abort();
}

#[tokio::test]
async fn late_gone_cannot_remove_recreated_subscription() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("events.json");
    let store = SubscriptionStore::new(path.clone(), Arc::new(MemorySecretStore::default()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    store.test_receiver.set(url.parse().unwrap()).unwrap();
    let (tx, mut rx) = async_mpsc::channel(2);
    let gate = Arc::new(tokio::sync::Notify::new());
    let wait = gate.clone();
    let handler = move |Json(body): Json<Value>| {
        let (tx, wait) = (tx.clone(), wait.clone());
        async move {
            if body["type"] == "verification" {
                return Json(json!({"challenge":body["challenge"]})).into_response();
            }
            let id = body["eventId"].as_str().unwrap();
            tx.send(id.to_owned()).await.unwrap();
            if id == "old" {
                wait.notified().await;
                return StatusCode::GONE.into_response();
            }
            StatusCode::OK.into_response()
        }
    };
    let router = Router::new().route("/", post(handler));
    let callback = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let runtime = runtime();
    let server = McpServer::start(runtime.clone(), options(store, Arc::default()))
        .await
        .unwrap();
    let mut client = TestClient::new(server.endpoint(), Some("one"));
    client.initialize().await;
    let params = json!({"name":"probe.done","delivery":{
        "mode":"webhook","url":"https://hooks.example.com/events",
        "secret":format!("whsec_{}",STANDARD.encode([1u8;32]))
    }});
    let first = client.rpc("events/subscribe", params.clone()).await;
    let id = first["id"].as_str().unwrap();
    let read =
        || serde_json::from_slice::<Value>(&std::fs::read(&path).unwrap()).unwrap()[id].clone();
    let old = read();
    emit(&runtime, "old", "yes");
    assert_eq!(timeout(WAIT, rx.recv()).await.unwrap().unwrap(), "old");
    client.rpc("events/unsubscribe", params.clone()).await;
    let second = client.rpc("events/subscribe", params).await;
    assert_eq!(second["id"], id);
    let new = read();
    assert_eq!(old["version"], 1);
    assert_eq!(new["version"], 1);
    assert_ne!(old["instance_id"], new["instance_id"]);

    // 等待 410 条件删除完成，避免新事件抢先投递而掩盖误删。
    let mut audit = runtime.bot_tools.subscribe_audit();
    gate.notify_one();
    timeout(WAIT, async {
        while audit.recv().await.unwrap().summary != "HTTP 410" {}
    })
    .await
    .unwrap();
    assert_eq!(read(), new);
    emit(&runtime, "new", "yes");
    assert_eq!(timeout(WAIT, rx.recv()).await.unwrap().unwrap(), "new");
    server.shutdown().await.unwrap();
    callback.abort();
}
