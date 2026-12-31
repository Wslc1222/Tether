use super::*;

fn fixture() -> Bridge {
    let mut bridge = Bridge {
        devices: Some(vec![Device {
            id: "pixel".into(),
            name: "Pixel".into(),
            token: "original".into(),
        }]),
        identity: Some(Identity {
            host_id: "mac-test".into(),
            host_key: "key".into(),
            had_secure_relay: false,
        }),
        ..Default::default()
    };
    bridge.local.fingerprint = "ab".repeat(32);
    bridge
}

struct Phone(mpsc::Receiver<lan::Queued>);
impl Phone {
    fn try_recv(&mut self) -> Result<Value, mpsc::error::TryRecvError> {
        Ok(serde_json::from_str(&self.0.try_recv()?.text).unwrap())
    }
}

fn phone(b: &mut Bridge, id: u64) -> Phone {
    let (outgoing, rx) = lan::Outgoing::channel();
    b.relay_event(relay::Event::LanReady { id, outgoing });
    Phone(rx)
}

fn request(b: &mut Bridge, conn: u64, id: &str) {
    b.relay_event(relay::Event::Forward{
        conn_id:ConnKey::Lan(conn),
        payload:json!({"type":"auth.lan_request","device_id":id,"device_name":"测试手机","nonce":"00000000000000000000000000000003"})
    });
}

fn finish_write(b: &mut Bridge, ok: bool) -> Vec<Device> {
    let writes = b
        .outbox
        .iter()
        .filter_map(|f| match f {
            Frame::Request { id, method, params }
                if method == "app.secrets_set" && params["key"] == DEVICES_KEY =>
            {
                Some((id.clone(), params["value"].clone()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(writes.len(), 1);
    b.outbox.clear();
    b.host_frame(Frame::Response {
        id: writes[0].0.clone(),
        ok,
        result: ok.then(|| json!({})),
        error: (!ok).then(|| Error::new("unavailable", "Keychain")),
    });
    serde_json::from_str(writes[0].1.as_str().unwrap()).unwrap()
}

#[test]
fn latest_approval_only_and_expiry_capacity_disconnect() {
    let mut b = fixture();
    let mut old = phone(&mut b, 1);
    let mut new = phone(&mut b, 2);
    request(&mut b, 1, "pixel");
    let first = old.try_recv().unwrap();
    assert_eq!(first["payload"]["expires_in_sec"], 60);
    request(&mut b, 2, "pixel");
    assert_eq!(
        old.try_recv().unwrap()["payload"]["code"],
        "lan_request_superseded"
    );
    let next = new.try_recv().unwrap();
    assert_ne!(
        first["payload"]["request_id"],
        next["payload"]["request_id"]
    );
    b.ui_action("lan_allow:lan-req-1");
    assert!(b.writes.is_empty());
    b.ui_action("lan_deny:lan-req-2");
    assert_eq!(
        new.try_recv().unwrap()["payload"]["code"],
        "lan_request_rejected"
    );
    request(&mut b, 2, "pixel");
    let _ = new.try_recv().unwrap();
    b.local.requests[0].expires = Instant::now();
    b.ui_action("lan_allow:lan-req-3");
    assert_eq!(
        new.try_recv().unwrap()["payload"]["code"],
        "lan_request_expired"
    );
    let mut receivers = Vec::new();
    for id in 3..=8 {
        let mut rx = phone(&mut b, id);
        request(&mut b, id, &id.to_string());
        let result = rx.try_recv().unwrap();
        if id == 8 {
            assert_eq!(result["payload"]["code"], "unavailable");
        }
        receivers.push(rx);
    }
    assert_eq!(b.local.requests.len(), 5);
    b.connection_closed(&ConnKey::Lan(3));
    b.ui_action("lan_allow:lan-req-4");
    assert_eq!(b.local.requests.len(), 4);
    assert!(b.writes.is_empty());
}

#[test]
fn failed_repair_preserves_event_sequence_and_inflight_rpc() {
    let mut b = fixture();
    let (tx, mut old) = mpsc::channel(8);
    b.outgoing = Some(tx);
    let key = ConnKey::Relay("existing".into());
    b.authenticate_surface(key.clone(), "pixel".into(), true);
    let target = b.target(key);
    b.publish_event("core.session_event".into(), json!({"text":"before"}));
    b.mobile_rpc(
        target.clone(),
        Id::Number(42),
        "core.get_session".into(),
        json!({"session_id":"s1"}),
    );
    let Some(Frame::Request { id, .. }) = b.outbox.pop() else {
        panic!("缺少宿主 RPC")
    };

    let mut new = phone(&mut b, 1);
    request(&mut b, 1, "pixel");
    assert_eq!(
        new.try_recv().unwrap()["payload"]["type"],
        "auth.lan_pending"
    );
    b.ui_action("lan_allow:lan-req-1");
    b.publish_event("core.session_event".into(), json!({"text":"during"}));
    b.host_frame(Frame::Response {
        id,
        ok: true,
        result: Some(json!({"id":"s1"})),
        error: None,
    });
    let valid_during_write = b.valid_device_token("pixel", "original");
    finish_write(&mut b, false);
    assert_eq!(new.try_recv().unwrap()["payload"]["code"], "unavailable");
    b.publish_event("core.session_event".into(), json!({"text":"after"}));

    assert_eq!(old.try_recv().unwrap()["payload"]["seq"], 1);
    assert_eq!(old.try_recv().unwrap()["payload"]["seq"], 2);
    assert_eq!(
        old.try_recv().unwrap()["payload"],
        json!({"type":"rpc.res","id":42,"ok":true,"result":{"id":"s1"}})
    );
    assert_eq!(old.try_recv().unwrap()["payload"]["seq"], 3);
    assert!(valid_during_write && b.is_authenticated(&target));
    assert!(b.valid_device_token("pixel", "original"));
}

#[test]
fn repair_revokes_old_connection_only_after_commit() {
    let mut b = fixture();
    let mut old = phone(&mut b, 1);
    let mut new = phone(&mut b, 2);
    let key = ConnKey::Lan(1);
    b.authenticate_surface(key.clone(), "pixel".into(), true);
    let target = b.target(key);
    request(&mut b, 2, "pixel");
    let _ = new.try_recv().unwrap();
    b.ui_action("lan_allow:lan-req-1");
    assert!(b.is_authenticated(&target));
    assert!(old.try_recv().is_err());
    finish_write(&mut b, true);
    assert_eq!(new.try_recv().unwrap()["payload"]["type"], "auth.paired");
    assert_eq!(
        old.try_recv().unwrap()["payload"]["code"],
        "invalid_device_token"
    );
    assert!(!b.is_authenticated(&target));
    assert!(!b.valid_device_token("pixel", "original"));
    b.publish_event("core.session_event".into(), json!({}));
    assert!(old.try_recv().is_err());
}

#[test]
fn approval_schema_sas_and_paired_config() {
    let mut b = fixture();
    let mut rx = phone(&mut b, 1);
    b.settings.relay_url = "wss://relay.example/".into();
    b.settings.relay_access_token = "secret".into();
    b.paused = true;
    b.mobile_frame(b.target(ConnKey::Lan(1)),json!({"type":"auth.lan_request","device_id":"pixel","device_name":"测试手机","nonce":"00000000000000000000000000000003","initiated_by":"host"}));
    assert_eq!(
        rx.try_recv().unwrap()["payload"]["type"],
        "auth.lan_pending"
    );
    let schema = serde_json::from_str(include_str!(
        "../../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let mut rendered = 0;
    for frame in &b.outbox {
        let value = json!(frame);
        validator.validate(&value).unwrap();
        assert!(!value.to_string().contains("secret"));
        if value["event"] == "ui.render" {
            let root = &value["params"]["root"];
            serde_json::from_value::<tether_plugins::UiNode>(root.clone()).unwrap();
            assert!(root.to_string().contains("091 · 301"));
            assert!(root.to_string().contains("lan_allow:lan-req-1"));
            rendered += 1;
        }
    }
    assert_eq!(rendered, 2);
    b.ui_action("lan_allow:lan-req-1");
    assert!(rx.try_recv().is_err());
    let stored = finish_write(&mut b, true);
    let reply = rx.try_recv().unwrap();
    assert_eq!(reply["payload"]["device_token"], stored[0].token);
    assert_eq!(reply["payload"]["cert_fingerprint"], "ab".repeat(32));
    assert_eq!(reply["payload"]["host_info"]["transport"], "局域网直连");
    assert_eq!(
        reply["payload"]["relay_config"],
        json!({"relay_url":"wss://relay.example","relay_access_token":"secret"})
    );
    assert!(!b.valid_device_token("pixel", "original"));
}

#[test]
fn interrupted_repair_restores_old_record_before_queued_qr_and_revocation() {
    let mut b = fixture();
    let mut rx = phone(&mut b, 1);
    let (tx, mut relay_rx) = mpsc::channel(8);
    b.outgoing = Some(tx);
    let mut old = phone(&mut b, 2);
    b.authenticate_surface(ConnKey::Lan(2), "pixel".into(), true);
    b.publish_event("core.session_event".into(), json!(1));
    request(&mut b, 1, "pixel");
    let _ = rx.try_recv().unwrap();
    b.ui_action("lan_allow:lan-req-1");
    let pair = PairCode::generate(Instant::now()).unwrap();
    let code = pair.live(Instant::now()).unwrap().to_owned();
    b.pair = Some(pair);
    b.mobile_frame(
        b.target(ConnKey::Relay("uuid".into())),
        json!({"type":"auth.pair","pair_code":code,"device_id":"new","device_name":"新手机"}),
    );
    b.apply_device_change(DeviceWrite::Revoke { id: "pixel".into() });
    b.publish_event("core.session_event".into(), json!(2));
    b.relay_event(relay::Event::ClientDisconnected {
        conn_id: ConnKey::Lan(1),
    });
    assert_ne!(finish_write(&mut b, true)[0].token, "original");
    b.publish_event("core.session_event".into(), json!(3));
    assert_eq!(finish_write(&mut b, true)[0].token, "original");
    b.publish_event("core.session_event".into(), json!(4));
    for seq in 1..=4 {
        assert_eq!(old.try_recv().unwrap()["payload"]["seq"], seq);
    }
    assert_eq!(finish_write(&mut b, true).len(), 2);
    let reply = relay_rx.try_recv().unwrap();
    assert_eq!(reply["conn_id"], "uuid");
    assert_eq!(reply["payload"]["type"], "auth.paired");
    assert!(reply["payload"].get("cert_fingerprint").is_none());
    let stored = finish_write(&mut b, true);
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].id, "new");
    assert!(b.writes.is_empty());
    assert!(rx.try_recv().is_err());
}

#[test]
fn tls_only_config_and_no_pin_in_hello() {
    let mut b = fixture();
    let mut lan = phone(&mut b, 1);
    let (tx, mut relay) = mpsc::channel(16);
    b.outgoing = Some(tx);
    let relay_key = ConnKey::Relay("lan:1".into());
    b.mobile_frame(
        b.target(relay_key.clone()),
        json!({"type":"auth.lan_request"}),
    );
    let denied = relay.try_recv().unwrap();
    assert_eq!(denied["conn_id"], "lan:1");
    assert_eq!(denied["payload"]["code"], "forbidden");
    for (url, expected) in [
        ("ws://test", Value::Null),
        (
            "wss://test",
            json!({"relay_url":"wss://test","relay_access_token":null}),
        ),
        ("", json!({"cleared":true})),
    ] {
        b.settings.relay_url = url.into();
        b.identity.as_mut().unwrap().had_secure_relay = true;
        b.relay_config = relay::parse_url(url).map(|url| relay::Config {
            url,
            host_id: "mac-test".into(),
            host_key: "key".into(),
            access: String::new(),
        });
        for key in [ConnKey::Lan(1), relay_key.clone()] {
            let direct = matches!(key, ConnKey::Lan(_));
            b.answer_snapshot(SnapshotReply::Hello {
                target: b.target(key),
                device_id: "pixel".into(),
                since_seq: 0,
                stream_id: None,
                supports_bots: true,
                snapshot_sync: false,
                started: Instant::now(),
                mode: SnapshotMode::default(),
            });
            let frame = if direct {
                lan.try_recv()
            } else {
                relay.try_recv()
            }
            .unwrap();
            let payload = &frame["payload"];
            assert_eq!(payload["type"], "auth.ok");
            assert!(
                payload.get("lan_cert_fingerprint").is_none()
                    && payload.get("cert_fingerprint").is_none()
            );
            assert_eq!(
                payload["host_info"]["transport"],
                if direct {
                    "局域网直连"
                } else {
                    "自建中继"
                }
            );
            if direct || !url.is_empty() {
                assert_eq!(payload["relay_config"], expected);
            } else {
                assert!(payload.get("relay_config").is_none());
            }
        }
    }
}

#[test]
fn broadcast_isolates_transports_legacy_clients_and_mounts() {
    let mut b = fixture();
    let (tx, mut relay) = mpsc::channel(16);
    b.outgoing = Some(tx);
    let mut current = phone(&mut b, 1);
    let mut legacy = phone(&mut b, 2);
    let uuid = uuid::Uuid::new_v4().to_string();
    let remote = ConnKey::Relay(uuid.clone());
    b.authenticate_surface(remote.clone(), "pixel".into(), true);
    b.authenticate_surface(ConnKey::Relay("other".into()), "old".into(), false);
    b.authenticate_surface(ConnKey::Lan(1), "pixel".into(), true);
    b.authenticate_surface(ConnKey::Lan(2), "old".into(), false);
    b.publish_event(
        "bots.status_changed".into(),
        json!({"status":{"bot_id":"test"}}),
    );
    for (id, rx, event) in [
        (&*uuid, &mut current, "bots.status_changed"),
        ("other", &mut legacy, "brains.status_changed"),
    ] {
        let r = relay.try_recv().unwrap();
        assert_eq!(r["conn_ids"], json!([id]));
        let l = rx.try_recv().unwrap();
        assert_eq!(l["type"], "relay.forward");
        assert!(l.get("conn_id").is_none());
        assert_eq!(r["payload"], l["payload"]);
        assert_eq!(l["payload"]["event"], event);
    }
    let direct = b.target(ConnKey::Lan(1));
    let old = b.target(remote);
    b.mobile_rpc(
        direct.clone(),
        Id::Number(1),
        "plugins.set_slot_visible".into(),
        json!({"plugin_id":"demo","slot":"main_view","visible":true}),
    );
    b.live_plugin_event(
        "plugins.view_updated".into(),
        json!({"plugin_id":"demo","slot":"main_view","root":{}}),
    );
    assert_eq!(
        current.try_recv().unwrap()["payload"]["event"],
        "plugins.view_updated"
    );
    assert!(legacy.try_recv().is_err() && relay.try_recv().is_err());
    b.relay_event(relay::Event::Disconnected);
    assert!(b.is_authenticated(&direct));
    assert!(!b.is_authenticated(&old));
    let releases: Vec<_> = b
        .outbox
        .iter()
        .filter_map(|f| match f {
            Frame::Event { event, params } if event == "plugins.release_surface" => {
                Some(params["surface_id"].as_str().unwrap())
            }
            _ => None,
        })
        .collect();
    assert!(releases.contains(&old.surface_id().as_str()));
    assert!(!releases.contains(&direct.surface_id().as_str()));
    b.live_plugin_event(
        "plugins.surface_event".into(),
        json!({"surface_id":direct.surface_id(),"plugin_id":"demo","kind":"toast"}),
    );
    assert_eq!(
        current.try_recv().unwrap()["payload"]["data"]["kind"],
        "toast"
    );
}

#[test]
fn tls_failures_keep_relay_and_disable_listener() {
    for failure in [
        Call::LoadTls,
        Call::SaveTls(lan::Identity::generate().unwrap()),
    ] {
        let mut b = fixture();
        let (tx, mut rx) = mpsc::channel(8);
        b.outgoing = Some(tx);
        b.call_finished(failure, Err(Error::new("unavailable", "Keychain")));
        assert!(b.local.error.is_some() && b.local.port.is_none());
        assert!(b.local.outgoing.is_empty());
        b.forward(&b.target(ConnKey::Relay("test".into())), json!({"ok":true}));
        assert_eq!(rx.try_recv().unwrap()["payload"]["ok"], true);
    }
}

#[test]
fn revoke_invalidates_both_transports_and_waiting_hello_and_card() {
    let mut b = fixture();
    let (tx, mut relay) = mpsc::channel(8);
    b.outgoing = Some(tx);
    let mut lan = phone(&mut b, 1);
    let mut hello = phone(&mut b, 2);
    let mut card = phone(&mut b, 3);
    b.authenticate_surface(ConnKey::Relay("uuid".into()), "pixel".into(), true);
    b.authenticate_surface(ConnKey::Lan(1), "pixel".into(), true);
    b.mobile_frame(
        b.target(ConnKey::Lan(2)),
        json!({"type":"auth.hello","device_id":"pixel","device_token":"original"}),
    );
    request(&mut b, 3, "pixel");
    assert_eq!(
        card.try_recv().unwrap()["payload"]["type"],
        "auth.lan_pending"
    );
    b.ui_action("revoke_device:pixel");
    b.ui_action("confirm_revoke:pixel");
    assert!(finish_write(&mut b, true).is_empty());
    assert!(b.surfaces.is_empty() && b.snapshot_waiters.is_empty() && b.local.requests.is_empty());
    assert_eq!(
        relay.try_recv().unwrap()["payload"]["code"],
        "invalid_device_token"
    );
    for rx in [&mut lan, &mut hello] {
        assert_eq!(
            rx.try_recv().unwrap()["payload"]["code"],
            "invalid_device_token"
        );
    }
    assert_eq!(
        card.try_recv().unwrap()["payload"]["code"],
        "lan_request_superseded"
    );
}

#[tokio::test]
async fn invite_uses_utf8_length_and_only_public_host_fields() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut b = fixture();
    b.settings.relay_access_token = "secret".into();
    b.settings.host_name = "我的 Mac".into();
    b.local.port = Some(54678);
    b.local.phones.insert(
        "phone".into(),
        bonjour::Phone {
            name: "手机".into(),
            addr: server.local_addr().unwrap(),
        },
    );
    b.ui_action("lan_invite:phone");
    let (mut stream, _) = tokio::time::timeout(Duration::from_secs(2), server.accept())
        .await
        .unwrap()
        .unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        request.push(stream.read_u8().await.unwrap());
    }
    let header = String::from_utf8(request).unwrap();
    assert!(header.starts_with("POST /tether/lan-invite HTTP/1.1\r\n"));
    assert!(!header.to_lowercase().contains("authorization") && !header.contains("secret"));
    let length = header
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: "))
        .unwrap()
        .parse()
        .unwrap();
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({"v":1,"host_id":"mac-test","host_name":"我的 Mac","lan_port":54678,"cert_fp_prefix":"abababababababab","os_version":b.os_version,"tether_version":b.host_version})
    );
    stream
        .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n")
        .await
        .unwrap();
    assert!(b.invites.join_next().await.unwrap().unwrap());
}

fn last_event<'a>(bridge: &'a Bridge, name: &str) -> &'a Value {
    bridge
        .outbox
        .iter()
        .rev()
        .find_map(|frame| match frame {
            Frame::Event { event, params } if event == name => Some(params),
            _ => None,
        })
        .unwrap()
}

#[test]
fn badge_priority_follows_approval_relay_and_device_changes() {
    let mut b = fixture();
    b.authenticated.insert(ConnKey::Lan(2), "pixel".into());
    b.authenticated.insert(ConnKey::Lan(3), "pixel".into());
    b.settings.relay_url = "invalid".into();
    let _phone = phone(&mut b, 1);
    request(&mut b, 1, "other");
    let check = |b: &Bridge, count, dot, tone: Option<&str>, tooltip: Option<&str>| {
        assert_eq!(
            last_event(b, "ui.set_badge"),
            &json!({"target":"header","action_id":"mobile_status",
            "count":count,"dot":dot,"tone":tone,"tooltip":tooltip})
        );
    };
    check(
        &b,
        1,
        false,
        Some("warning"),
        Some("手机远控 · 1 个待核对请求"),
    );
    b.ui_action("lan_deny:lan-req-1");
    check(
        &b,
        0,
        true,
        Some("warning"),
        Some("手机远控 · 中继地址无效"),
    );
    b.settings.relay_url = "wss://relay.example".into();
    b.relay_config = Some(relay::Config {
        url: Url::parse(&b.settings.relay_url).unwrap(),
        host_id: "mac-test".into(),
        host_key: "key".into(),
        access: String::new(),
    });
    b.relay_event(relay::Event::Disconnected);
    check(&b, 0, true, Some("warning"), Some("手机远控 · 中继重连中"));
    b.relay_event(relay::Event::Ready {
        outgoing: mpsc::channel(1).0,
    });
    check(
        &b,
        0,
        true,
        Some("success"),
        Some("手机远控 · 1 台设备在线"),
    );
    b.connection_closed(&ConnKey::Lan(2));
    check(
        &b,
        0,
        true,
        Some("success"),
        Some("手机远控 · 1 台设备在线"),
    );
    b.connection_closed(&ConnKey::Lan(3));
    check(&b, 0, false, None, None);
}

#[test]
fn regenerate_in_popover_preserves_view_and_expiry_removes_link() {
    let mut b = fixture();
    b.relay_config = Some(relay::Config {
        url: Url::parse("wss://relay.example").unwrap(),
        host_id: "mac-test".into(),
        host_key: "key".into(),
        access: "test-access".into(),
    });
    b.outgoing = Some(mpsc::channel(1).0);
    b.ui_action(ui::GENERATE_ACTION);
    assert!(!b.pairing_open);
    let original = b.pair_link().unwrap().1;
    b.ui_action(ui::OPEN_ACTION);
    assert_eq!(original, b.pair_link().unwrap().1);
    assert!(b.pairing_open);
    b.ui_action(ui::GENERATE_ACTION);
    assert!(b.pairing_open);
    b.pair = Some(PairCode::generate(Instant::now() - Duration::from_secs(301)).unwrap());
    b.outbox.clear();
    b.tick();
    assert!(b.pairing_open);
    b.ui_action(ui::COPY_ACTION);
    for frame in &b.outbox {
        let value = json!(frame);
        assert_ne!(value["method"], "app.clipboard_write");
        if value["event"] == "ui.render" {
            let tree = value["params"]["root"].to_string();
            assert!(tree.contains("配对码已过期") && tree.contains("\"disabled\":true"));
            assert!(!tree.contains("test-access") && !tree.contains("pair-qr"));
        }
    }
    b.ui_action(ui::REGENERATE_IN_POPOVER_ACTION);
    assert!(b.pairing_open && b.pair_link().is_some());
    b.ui_action(ui::BACK_ACTION);
    assert!(!b.pairing_open);
}

#[test]
fn concurrent_sas_patches_expire_independently_and_restore_invite() {
    let mut b = fixture();
    b.local.port = Some(1234);
    b.local.phones.insert(
        "nearby".into(),
        bonjour::Phone {
            name: "测试手机".into(),
            addr: "192.168.1.2:1234".parse().unwrap(),
        },
    );
    let _first = phone(&mut b, 1);
    let _second = phone(&mut b, 2);
    b.request_lan(
        b.target(ConnKey::Lan(1)),
        "nearby".into(),
        "测试手机".into(),
        "0".repeat(32),
        pairing::Initiator::Host,
    );
    request(&mut b, 2, "other");
    assert!(!last_event(&b, "ui.render")
        .to_string()
        .contains("lan_invite:nearby"));
    assert_eq!(last_event(&b, "ui.set_badge")["count"], 2);
    let now = Instant::now();
    b.local.requests[0].expires = now + Duration::from_secs(12);
    b.local.requests[1].expires = now + Duration::from_secs(40);
    b.outbox.clear();
    b.tick();
    for slot in SLOTS {
        for (key, label) in [
            ("sas-expiry:lan-req-1", "12 秒"),
            ("sas-expiry:lan-req-2", "40 秒"),
        ] {
            assert!(b
                .outbox
                .iter()
                .any(|frame| matches!(frame,Frame::Event{event,params}
                if event=="ui.render_patch" && params["slot"]==slot && params["key"]==key
                && params["node"]["key"]==key && params["node"]["value"]==label)));
        }
    }
    b.local.requests[0].expires = now;
    b.outbox.clear();
    b.tick();
    assert_eq!(last_event(&b, "ui.set_badge")["count"], 1);
    let tree = last_event(&b, "ui.render").to_string();
    assert!(tree.contains("lan_invite:nearby") && tree.contains("sas-expiry:lan-req-2"));
    assert!(!tree.contains("lan-req-1"));
    b.local.requests[0].expires = now;
    b.tick();
    assert_eq!(last_event(&b, "ui.set_badge")["count"], 0);
    assert!(!last_event(&b, "ui.render")
        .to_string()
        .contains("sas-expiry:"));
}

#[test]
fn sas_preempts_open_pairing_view_and_patches_match_visible_slots() {
    let mut b = fixture();
    b.relay_config = Some(relay::Config {
        url: Url::parse("wss://relay.example").unwrap(),
        host_id: "mac-test".into(),
        host_key: "key".into(),
        access: "test-access".into(),
    });
    b.outgoing = Some(mpsc::channel(1).0);
    b.ui_action(ui::OPEN_ACTION);
    assert!(b.pairing_open);
    let schema = serde_json::from_str(include_str!(
        "../../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();

    // 配对子页打开期间收到局域网配对请求：立即抢占回状态页并置顶 SAS 卡片。
    let mut rx = phone(&mut b, 1);
    b.outbox.clear();
    request(&mut b, 1, "pixel");
    assert_eq!(
        rx.try_recv().unwrap()["payload"]["type"],
        "auth.lan_pending"
    );
    assert!(!b.pairing_open);
    let mut saw_popover = false;
    let mut saw_settings = false;
    for frame in &b.outbox {
        let value = json!(frame);
        validator.validate(&value).unwrap();
        if value["event"] == "ui.render" {
            let root = &value["params"]["root"];
            serde_json::from_value::<tether_plugins::UiNode>(root.clone()).unwrap();
            match value["params"]["slot"].as_str() {
                Some("popover") => {
                    saw_popover = true;
                    assert_eq!(root["key"], "mobile-status");
                    assert_eq!(root["children"][1]["key"], "lan-req-1");
                    assert_eq!(root["children"][2]["kind"], "grid");
                    assert!(root.to_string().contains("sas-expiry:lan-req-1"));
                    assert!(!root.to_string().contains("pair-expiry"));
                    assert!(!root.to_string().contains("\"shield\""));
                }
                Some("settings_section") => {
                    saw_settings = true;
                    assert!(root.to_string().contains("sas-expiry:lan-req-1"));
                    assert!(root.to_string().contains("pair-expiry"));
                }
                _ => {}
            }
        }
    }
    assert!(saw_popover && saw_settings);

    // 抢占后 tick() 下发的增量补丁应与各自槽位可见节点精确匹配。
    b.outbox.clear();
    b.tick();
    assert!(b.outbox.iter().any(|f| matches!(f, Frame::Event { event, params }
        if event == "ui.render_patch" && params["slot"] == "popover" && params["key"] == "sas-expiry:lan-req-1")));
    assert!(b.outbox.iter().any(|f| matches!(f, Frame::Event { event, params }
        if event == "ui.render_patch" && params["slot"] == "settings_section" && params["key"] == "sas-expiry:lan-req-1")));
    assert!(b.outbox.iter().any(|f| matches!(f, Frame::Event { event, params }
        if event == "ui.render_patch" && params["slot"] == "settings_section" && params["key"] == "pair-expiry")));
    assert!(!b.outbox.iter().any(|f| matches!(f, Frame::Event { event, params }
        if event == "ui.render_patch" && params["slot"] == "popover" && params["key"] == "pair-expiry")));
}

fn hello(b: &mut Bridge, conn: u64, sync: bool) {
    let capabilities = if sync {
        json!(["bots", "snapshot_sync"])
    } else {
        json!(["bots"])
    };
    b.mobile_frame(b.target(ConnKey::Lan(conn)), json!({
        "type":"auth.hello","device_id":"pixel","device_token":"original","capabilities":capabilities
    }));
}

fn finish_queries(b: &mut Bridge, failed: Option<&str>, plugins: Value) {
    let calls: Vec<_> = b
        .pending
        .iter()
        .filter_map(|(id, (_, call))| {
            if let Call::Snapshot { method, .. } = call {
                Some((*id, *method))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(calls.len(), QUERIES.len());
    for (id, method) in calls {
        let value = match method {
            "bots.list" => json!({"bots":[],"statuses":[]}),
            "plugins.list" => json!({"plugins":plugins}),
            "core.get_permission_mode" => json!("read_only"),
            _ => json!({}),
        };
        b.host_frame(Frame::Response {
            id: Id::String(format!("mobile-bridge-{id}")),
            ok: failed != Some(method),
            result: Some(value),
            error: None,
        });
    }
}

#[test]
fn warm_hello_does_not_wait_for_refresh_and_only_real_changes_invalidate() {
    let mut b = fixture();
    b.refresh_snapshot(None);
    finish_queries(&mut b, None, json!([]));
    let mut current = phone(&mut b, 1);
    let mut legacy = phone(&mut b, 2);
    b.refresh_snapshot(None);
    hello(&mut b, 1, true);
    hello(&mut b, 2, false);
    for rx in [&mut current, &mut legacy] {
        assert_eq!(rx.try_recv().unwrap()["payload"]["type"], "auth.ok");
    }
    assert_eq!(b.snapshot_queries, 6);
    finish_queries(&mut b, None, json!([]));
    assert!(current.try_recv().is_err());
    for plugins in [
        json!([{"id":"p"}]),
        json!([{"id":"p","enabled":true}]),
        json!([]),
    ] {
        b.refresh_snapshot(None);
        finish_queries(&mut b, None, plugins.clone());
        assert_eq!(
            current.try_recv().unwrap()["payload"]["event"],
            "mobile.snapshot_invalidated"
        );
        assert!(current.try_recv().is_err() && legacy.try_recv().is_err());
        assert_eq!(b.snapshot.value(SnapshotMode::Full)["plugins"], plugins);
    }
    assert_eq!(b.feed.latest(), 0);
}

#[test]
fn cold_fallback_retries_then_converges_without_overwriting_live_changes() {
    let mut b = fixture();
    let mut current = phone(&mut b, 1);
    let mut legacy = phone(&mut b, 2);
    hello(&mut b, 1, true);
    hello(&mut b, 2, false);
    let old_stream = b.feed.stream_id().to_owned();
    b.host_event(
        "core.approval_updated".into(),
        json!({"session_id":"s","approval":{"session_id":"s","id":"first"}}),
    );
    b.host_event(
        "core.permission_mode_updated".into(),
        json!({"mode":"auto_execute"}),
    );
    b.tick();
    assert!(current.try_recv().is_err() && legacy.try_recv().is_err());
    for reply in &mut b.snapshot_waiters {
        if let SnapshotReply::Hello { started, .. } = reply {
            *started -= Duration::from_secs(3);
        }
    }
    b.tick();
    let auth = current.try_recv().unwrap();
    assert_eq!(auth["payload"]["type"], "auth.ok");
    assert_eq!(
        auth["payload"]["snapshot"]["pending_approvals"][0]["id"],
        "first"
    );
    assert!(legacy.try_recv().is_err());
    finish_queries(&mut b, Some("plugins.list"), json!([]));
    assert!(!b.snapshot_complete && b.snapshot_retry.is_some());
    assert_eq!(b.feed.stream_id(), old_stream);
    assert!(current.try_recv().is_err() && legacy.try_recv().is_err());
    b.snapshot_retry = Some(Instant::now());
    b.tick();
    b.host_event(
        "core.approval_updated".into(),
        json!({"session_id":"s","approval":{"session_id":"s","id":"latest"}}),
    );
    b.host_event(
        "core.permission_mode_updated".into(),
        json!({"mode":"full_access"}),
    );
    for seq in 4..=6 {
        assert_eq!(current.try_recv().unwrap()["payload"]["seq"], seq);
    }
    finish_queries(&mut b, None, json!([]));
    assert!(b.snapshot_complete);
    assert_ne!(b.feed.stream_id(), old_stream);
    assert_eq!(b.feed.latest(), 6);
    assert_eq!(
        current.try_recv().unwrap()["payload"],
        json!({"type":"event","seq":0,"event":"mobile.snapshot_invalidated","data":{}})
    );
    let auth = legacy.try_recv().unwrap();
    assert_eq!(auth["payload"]["type"], "auth.ok");
    assert_eq!(
        auth["payload"]["snapshot"]["pending_approvals"][0]["id"],
        "latest"
    );
    assert_eq!(
        auth["payload"]["snapshot"]["permission_mode"],
        "full_access"
    );
    assert_eq!(auth["payload"]["stream_id"], b.feed.stream_id());
    b.tick();
    assert!(current.try_recv().is_err() && legacy.try_recv().is_err());
}

#[test]
fn expired_legacy_hello_rotates_stream_even_if_client_disconnected() {
    let mut b = fixture();
    let mut rx = phone(&mut b, 1);
    hello(&mut b, 1, false);
    let SnapshotReply::Hello { started, .. } = &mut b.snapshot_waiters[0] else {
        panic!()
    };
    *started -= Duration::from_secs(8);
    b.tick();
    let auth = rx.try_recv().unwrap();
    assert_eq!(auth["payload"]["type"], "auth.ok");
    b.connection_closed(&ConnKey::Lan(1));
    for (deadline, _) in b.pending.values_mut() {
        *deadline = Instant::now();
    }
    b.tick();
    assert!(!b.snapshot_complete && b.snapshot_retry.is_some());
    b.snapshot_retry = Some(Instant::now());
    b.tick();
    finish_queries(&mut b, None, json!([]));
    assert_ne!(auth["payload"]["stream_id"], b.feed.stream_id());
    assert!(rx.try_recv().is_err());
}

#[test]
fn replaced_closed_and_repaired_hellos_never_receive_late_success() {
    let mut b = fixture();
    let mut current = phone(&mut b, 1);
    let mut closed = phone(&mut b, 2);
    hello(&mut b, 1, true);
    hello(&mut b, 1, false);
    hello(&mut b, 2, true);
    b.connection_closed(&ConnKey::Lan(2));
    assert_eq!(b.snapshot_waiters.len(), 1);
    finish_queries(&mut b, None, json!([]));
    assert_eq!(current.try_recv().unwrap()["payload"]["type"], "auth.ok");
    assert!(!b.surfaces[&ConnKey::Lan(1)].snapshot_sync);
    assert!(current.try_recv().is_err() && closed.try_recv().is_err());

    b.snapshot_complete = false;
    hello(&mut b, 1, true);
    let mut new = phone(&mut b, 3);
    request(&mut b, 3, "pixel");
    new.try_recv().unwrap();
    b.ui_action("lan_allow:lan-req-1");
    finish_write(&mut b, true);
    assert_eq!(
        current.try_recv().unwrap()["payload"]["code"],
        "invalid_device_token"
    );
    assert!(b.snapshot_waiters.is_empty());
    finish_queries(&mut b, None, json!([]));
    assert!(current.try_recv().is_err());
}

#[test]
fn full_pairing_queue_rolls_back_without_revoking_old_token() {
    let mut b = fixture();
    let _rx = phone(&mut b, 1);
    request(&mut b, 1, "pixel");
    b.ui_action("lan_allow:lan-req-1");
    let target = b.target(ConnKey::Lan(1));
    for _ in 1..lan::LAN_OUTGOING_CAPACITY {
        assert!(b.forward(&target, json!({})));
    }
    finish_write(&mut b, true);
    assert!(b.valid_device_token("pixel", "original"));
    assert!(!b.connected(&target));
    assert_eq!(finish_write(&mut b, true)[0].token, "original");
    assert!(b.writes.is_empty());
}

#[test]
fn ordered_summary_overflow_closes_link_and_keeps_replay_contiguous() {
    let mut b = fixture();
    let mut rx = phone(&mut b, 1);
    let key = ConnKey::Lan(1);
    b.authenticate_surface(key.clone(), "pixel".into(), true);
    let target = b.target(key);
    for _ in 0..lan::LAN_OUTGOING_CAPACITY {
        b.publish_event("mobile.summary_updated".into(), json!({}));
    }
    let next = b.feed.push("mobile.summary_updated".into(), json!({}));
    let frame = json!(next);
    assert!(!b.forward(&target, frame.clone()));
    assert!(!b.is_authenticated(&target) && !b.connected(&target));
    for seq in 1..=lan::LAN_OUTGOING_CAPACITY {
        assert_eq!(rx.try_recv().unwrap()["payload"]["seq"], seq);
    }
    assert_eq!(
        json!(b.feed.missed(lan::LAN_OUTGOING_CAPACITY as u64, None)),
        json!([frame])
    );
}

#[test]
fn failed_refresh_keeps_complete_baseline_and_rpc_reports_unavailable() {
    let mut b = fixture();
    let mut rx = phone(&mut b, 1);
    hello(&mut b, 1, true);
    finish_queries(&mut b, None, json!([{"id":"before"}]));
    rx.try_recv().unwrap();
    let key = ConnKey::Lan(1);
    b.mobile_rpc(
        b.target(key.clone()),
        Id::Number(1),
        "mobile.get_snapshot".into(),
        json!({}),
    );
    finish_queries(&mut b, Some("core.get_permission_mode"), json!([]));
    assert!(!b.snapshot_complete);
    assert_eq!(
        rx.try_recv().unwrap()["payload"]["error"]["code"],
        "unavailable"
    );
    assert_eq!(
        b.snapshot.value(SnapshotMode::Full)["plugins"][0]["id"],
        "before"
    );
    b.snapshot_retry = Some(Instant::now());
    b.tick();
    finish_queries(&mut b, None, json!([]));
    assert_eq!(
        rx.try_recv().unwrap()["payload"]["event"],
        "mobile.snapshot_invalidated"
    );
    b.mobile_rpc(
        b.target(key),
        Id::Number(2),
        "mobile.get_snapshot".into(),
        json!({}),
    );
    finish_queries(&mut b, None, json!([]));
    let rpc = rx.try_recv().unwrap();
    assert_eq!(rpc["payload"]["result"]["plugins"], json!([]));
    assert_eq!(rpc["payload"]["result"]["stream_id"], b.feed.stream_id());
    assert!(rx.try_recv().is_err());
}

#[test]
fn stale_queries_cannot_restore_deleted_approvals_or_plugins() {
    let mut b = fixture();
    let after = b.feed.latest();
    b.host_event("core.session_deleted".into(), json!({"session_id":"s"}));
    b.host_event(
        "plugins.changed".into(),
        json!({"change":"removed","plugin_id":"p","plugin":{"id":"p"}}),
    );
    b.merge_query(
        "core.list_pending_approvals",
        json!({"s":{"session_id":"s"}}),
        after,
    );
    b.merge_query("plugins.list", json!({"plugins":[{"id":"p"}]}), after);
    let snapshot = b.snapshot.value(SnapshotMode::Full);
    assert_eq!(snapshot["pending_approvals"], json!([]));
    assert_eq!(snapshot["plugins"], json!([]));
    b.host_event(
        "core.approval_updated".into(),
        json!({"session_id":"s","approval":{"session_id":"s","id":"new"}}),
    );
    b.merge_query("core.all_session_usages", json!({}), after);
    assert_eq!(
        b.snapshot.value(SnapshotMode::Full)["pending_approvals"][0]["id"],
        "new"
    );
}

#[test]
fn full_hello_queue_never_installs_authenticated_surface() {
    let mut b = fixture();
    let _rx = phone(&mut b, 1);
    let target = b.target(ConnKey::Lan(1));
    for _ in 0..lan::LAN_OUTGOING_CAPACITY {
        assert!(b.forward(&target, json!({})));
    }
    hello(&mut b, 1, true);
    finish_queries(&mut b, None, json!([]));
    assert!(!b.connected(&target));
    assert!(b.authenticated.is_empty() && b.surfaces.is_empty());
}

fn acknowledge_topics(b: &mut Bridge, live: bool) {
    let topics = if live {
        json!(["*", "plugins"])
    } else {
        json!([])
    };
    let mut requests = b.outbox.iter().filter_map(|frame| match frame {
        Frame::Request { id, method, params } if method == "events.subscribe" => {
            assert_eq!(params["topics"], topics);
            Some(id.clone())
        }
        _ => None,
    });
    let id = requests.next().expect("应切换事件主题");
    assert!(requests.next().is_none());
    b.outbox.clear();
    b.host_frame(Frame::Response {
        id,
        ok: true,
        result: Some(json!({"topics":topics})),
        error: None,
    });
}

fn idle_bridge() -> Bridge {
    let mut b = fixture();
    b.initialized = true;
    b.reconcile_subscription();
    acknowledge_topics(&mut b, false);
    assert!(b.next_tick().is_none());
    b
}

fn finish_baseline(b: &mut Bridge, title: &str) {
    let requests = std::mem::take(&mut b.outbox);
    let count = b.snapshot_queries;
    assert_eq!(count, 11);
    for frame in requests {
        let Frame::Request { id, method, .. } = frame else {
            continue;
        };
        let value = match method.as_str() {
            "core.list_sessions" => json!([{"id":"s","workspace_id":"w","title":title}]),
            "core.list_workspaces" => json!([{"id":"w"}]),
            "core.list_workspace_groups" => json!([{"id":"g"}]),
            "core.list_accounts" => json!([{"runner_id":"cli"}]),
            "core.list_runners" => json!([{"id":"cli"}]),
            "core.all_session_usages" => json!({"s":{"total":10}}),
            "bots.list" => json!({"bots":[],"statuses":[]}),
            "plugins.list" => json!({"plugins":[{"id":"old"}]}),
            "core.get_permission_mode" => json!("read_only"),
            "core.list_pending_questions" | "core.list_pending_approvals" => json!({}),
            _ => panic!("unexpected {method}"),
        };
        b.host_frame(Frame::Response {
            id,
            ok: true,
            result: Some(value),
            error: None,
        });
    }
    assert!(b.snapshot_complete);
}

#[test]
fn last_disconnect_invalidates_cursor_and_reconnect_replays_after_confirmed_baseline() {
    let mut b = idle_bridge();
    let mut first = phone(&mut b, 1);
    let connect = |b: &mut Bridge, id, since, stream_id| {
        b.relay_event(relay::Event::Forward { conn_id:ConnKey::Lan(id), payload:json!({
            "type":"auth.hello","device_id":"pixel","device_token":"original","capabilities":["bots","snapshot_sync"],
            "since_seq":since,"stream_id":stream_id
        })});
    };
    connect(&mut b, 1, 0_u64, Value::Null);
    assert_eq!(b.snapshot_queries, 0);
    acknowledge_topics(&mut b, true);
    finish_baseline(&mut b, "在线");
    let original = first.try_recv().unwrap()["payload"]["stream_id"].clone();
    b.host_frame(Frame::event(
        "core.session_event",
        json!({"event":{"id":"e1"}}),
    ));
    assert_eq!(first.try_recv().unwrap()["payload"]["seq"], 1);
    let mut second = phone(&mut b, 2);
    connect(&mut b, 2, 1, original.clone());
    assert_eq!(second.try_recv().unwrap()["payload"]["stream_id"], original);
    b.relay_event(relay::Event::ClientDisconnected {
        conn_id: ConnKey::Lan(1),
    });
    assert_eq!(b.feed.stream_id(), original);
    b.relay_event(relay::Event::ClientDisconnected {
        conn_id: ConnKey::Lan(2),
    });
    assert_ne!(b.feed.stream_id(), original);
    assert_eq!(b.feed.latest(), 0);
    b.host_frame(Frame::event(
        "core.session_event",
        json!({"event":{"id":"stale"}}),
    ));
    assert_eq!(b.feed.latest(), 0);

    // 退订确认仍在途中时重连，不能并发发送相反的订阅。
    let mut next = phone(&mut b, 3);
    connect(&mut b, 3, 1, original.clone());
    acknowledge_topics(&mut b, false);
    assert_eq!(b.snapshot_queries, 0);
    acknowledge_topics(&mut b, true);
    b.host_frame(Frame::event(
        "core.usage_updated",
        json!({"session_id":"s","usage":{"total":42}}),
    ));
    b.host_frame(Frame::event(
        "plugins.changed",
        json!({"plugin_id":"old","change":"removed"}),
    ));
    b.host_frame(Frame::event(
        "plugins.changed",
        json!({"plugin_id":"new","plugin":{"id":"new"}}),
    ));
    assert!(next.try_recv().is_err());
    finish_baseline(&mut b, "离线期间修改");
    let auth = next.try_recv().unwrap()["payload"].clone();
    assert_eq!(auth["type"], "auth.ok");
    assert_ne!(auth["stream_id"], original);
    assert_eq!(auth["missed_events"], json!([]));
    assert_eq!(auth["snapshot"]["sessions"][0]["title"], "离线期间修改");
    assert_eq!(auth["snapshot"]["sessions"][0]["usage"]["total"], 42);
    assert_eq!(auth["snapshot"]["plugins"], json!([{"id":"new"}]));
    assert_eq!(auth["snapshot"]["accounts"][0]["runner_id"], "cli");
    b.host_frame(Frame::event(
        "core.session_event",
        json!({"event":{"id":"next"}}),
    ));
    let event = next.try_recv().unwrap();
    assert_eq!(
        event["payload"]["seq"],
        auth["latest_seq"].as_u64().unwrap() + 1
    );
    assert_eq!(event["payload"]["data"]["event"]["id"], "next");
}

#[test]
fn unconfirmed_subscription_never_returns_stale_auth_and_idle_has_no_timer() {
    let mut b = idle_bridge();
    let mut rx = phone(&mut b, 1);
    b.relay_event(relay::Event::Forward { conn_id:ConnKey::Lan(1), payload:json!({
        "type":"auth.hello","device_id":"pixel","device_token":"original","capabilities":["snapshot_sync"]
    })});
    let Frame::Request { id, .. } = b.outbox.pop().unwrap() else {
        panic!()
    };
    b.host_frame(Frame::Response {
        id,
        ok: true,
        result: Some(json!({"topics":["*"]})),
        error: None,
    });
    assert_eq!(b.snapshot_queries, 0);
    assert!(b.next_tick().is_some());
    let SnapshotReply::Hello { started, .. } = &mut b.snapshot_waiters[0] else {
        panic!()
    };
    *started -= Duration::from_secs(4);
    b.tick();
    assert_eq!(rx.try_recv().unwrap()["payload"]["type"], "auth.error");
    assert!(b.authenticated.is_empty());
    b.subscription = Subscription::Retry(Instant::now());
    b.tick();
    acknowledge_topics(&mut b, false);
    assert!(b.next_tick().is_none());
    let deadline = Instant::now() + Duration::from_secs(9);
    b.snapshot_retry = Some(deadline);
    assert_eq!(b.next_tick(), Some(deadline));
    b.snapshot_retry = None;
    b.call("app.secrets_get", json!({}), Call::Notify);
    assert_eq!(
        b.next_tick(),
        Some(b.pending.first_key_value().unwrap().1 .0)
    );
}

#[test]
fn startup_unsubscribes_and_idle_probes_refresh_counts_without_view_streams() {
    let mut b = fixture();
    b.host_frame(Frame::event(
        "host.init",
        json!({
            "data_dir":"/tmp","host_version":"1","settings":{"lan_enabled":false},
            "snapshot":{"sessions":[{"id":"stale"}]}
        }),
    ));
    assert_eq!(b.snapshot_queries, 0);
    acknowledge_topics(&mut b, false);
    let mut rx = phone(&mut b, 1);
    b.relay_event(relay::Event::Forward {
        conn_id: ConnKey::Lan(1),
        payload: json!({
            "type":"auth.probe","device_id":"pixel","device_token":"original"
        }),
    });
    for frame in std::mem::take(&mut b.outbox) {
        let Frame::Request { id, method, .. } = frame else {
            continue;
        };
        let value = match method.as_str() {
            "core.list_sessions" => json!([{"id":"s","status":"running"},{"id":"s2"}]),
            "core.list_runners" => json!([{"id":"cli"}]),
            "core.list_pending_questions" => json!({"s2":{"session_id":"s2"}}),
            "core.list_pending_approvals" => json!({}),
            _ => panic!("unexpected {method}"),
        };
        b.host_frame(Frame::Response {
            id,
            ok: true,
            result: Some(value),
            error: None,
        });
    }
    let probe = rx.try_recv().unwrap();
    assert_eq!(probe["payload"]["type"], "auth.probe_ok");
    assert_eq!(probe["payload"]["runner_ids"], json!(["cli"]));
    assert_eq!(probe["payload"]["pending_count"], 1);
    assert_eq!(probe["payload"]["running_count"], 1);
    assert_eq!(probe["payload"]["session_total"], 2);
    assert!(b.authenticated.is_empty() && b.subscription == Subscription::Idle);
    assert_eq!(b.feed.latest(), 0);
}

#[test]
fn disconnect_during_restore_discards_late_queries_and_cancels_retry_deadlines() {
    let mut b = idle_bridge();
    let mut rx = phone(&mut b, 1);
    b.relay_event(relay::Event::Forward {
        conn_id: ConnKey::Lan(1),
        payload: json!({
            "type":"auth.hello","device_id":"pixel","device_token":"original"
        }),
    });
    acknowledge_topics(&mut b, true);
    let stale = std::mem::take(&mut b.outbox);
    b.relay_event(relay::Event::ClientDisconnected {
        conn_id: ConnKey::Lan(1),
    });
    acknowledge_topics(&mut b, false);
    for request in stale {
        if let Frame::Request { id, .. } = request {
            b.host_frame(Frame::Response {
                id,
                ok: true,
                result: Some(json!([])),
                error: None,
            });
        }
    }
    assert!(rx.try_recv().is_err());
    assert!(b.next_tick().is_none());
    assert!(!b.snapshot_complete && b.snapshot_waiters.is_empty());
    assert_eq!(b.snapshot_queries, 0);
}
