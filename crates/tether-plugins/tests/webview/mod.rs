use super::{discover, runtime, wait_change, write_plugin, TestBridge, WAIT};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tether_core::{bot_tools::BotAuditEvent, RuntimeEvent};
use tether_plugins::{
    settings::{MemorySecretStore, PluginSettingsStore},
    PluginAppState, PluginChange, PluginHost, PluginSlot, PluginState, PluginTheme,
};
use tokio::{sync::broadcast::error::TryRecvError, time::timeout};

pub(super) const FRONTEND_MANIFEST: &str = r#"
protocol_version = 3
id = "frontend"
name = "前端插件"
version = "1.0.0"
slots = ["main_view"]
subscribe = ["sessions"]

[entries.rail]
icon = "list"
label = "前端插件"
target = "main_view"
sidebar_mode = "none"

[webview]
entry = "dist/index.HTmL"

[[settings]]
key = "title"
kind = "text"
label = "标题"
default = "初始标题"
"#;

fn write_frontend(root: &Path, id: &str) -> PathBuf {
    let dir = root.join(id);
    fs::create_dir_all(dir.join("dist")).unwrap();
    fs::write(dir.join("dist/index.HTmL"), "<html></html>").unwrap();
    let manifest = dir.join("plugin.toml");
    fs::write(&manifest, FRONTEND_MANIFEST.replace("frontend", id)).unwrap();
    manifest
}

#[tokio::test]
async fn bundled_webview_example_activates_without_a_child_process() {
    let temp = tempfile::tempdir().unwrap();
    let host = discover(runtime(), temp.path(), [super::example_root()]);
    let id = "hello-webview";
    host.set_active_webview(Some(id)).unwrap();
    host.ensure_started(id).await.unwrap();
    let plugin = host.snapshot(id).unwrap();
    assert!(plugin.pid.is_none());
    assert!(plugin.manifest.entry.is_none());
    assert_eq!(
        host.webview_init_payload(id).unwrap()["settings"]["greeting"],
        "你好，Tether WebView！"
    );
}

#[test]
fn webview_manifests_and_schema_enforce_frontend_constraints() {
    let temp = tempfile::tempdir().unwrap();
    let path = write_frontend(temp.path(), "frontend");
    let frontend: Value = toml::from_str(FRONTEND_MANIFEST).unwrap();
    let manifests = jsonschema::draft202012::new(
        &serde_json::from_str(include_str!(
            "../../../../schemas/plugin-manifest-v3.schema.json"
        ))
        .unwrap(),
    )
    .unwrap();

    let mut hybrid = frontend.clone();
    hybrid["remote_surface"] = json!(true);
    hybrid["entry"] = json!("python3 main.py");
    hybrid["slots"] = json!(["main_view", "right_panel", "left_sidebar"]);
    hybrid["entries"]["rail"]["sidebar_mode"] = json!("plugin");
    hybrid["mcp"] = json!({});
    hybrid["runners"] = json!([{"id": "executor"}]);
    for manifest in [&frontend, &hybrid] {
        manifests.validate(manifest).unwrap();
        fs::write(&path, toml::to_string(manifest).unwrap()).unwrap();
        let host = discover(runtime(), temp.path(), [temp.path()]);
        assert!(
            host.discovery_issues().is_empty(),
            "{:?}",
            host.discovery_issues()
        );
        let spec = host.snapshot("frontend").unwrap().manifest;
        assert_eq!(spec.webview.unwrap().entry, "dist/index.HTmL");
        assert_eq!(spec.entry.is_some(), manifest.get("entry").is_some());
    }

    for (key, value) in [
        ("remote_surface", json!(true)),
        ("webview", json!({"entry": ""})),
        ("webview", json!({"entry": "../outside.html"})),
        ("webview", json!({"entry": "dist/../dist/index.HTmL"})),
        (
            "webview",
            json!({"entry": path.with_file_name("dist").join("index.HTmL")}),
        ),
        ("webview", json!({"entry": "C:/index.html"})),
        ("webview", json!({"entry": r"dist\..\index.html"})),
        ("webview", json!({"entry": "dist/a\0.html"})),
        ("webview", json!({"entry": "dist/missing.js"})),
        ("slots", json!([])),
        ("slots", json!(["main_view", "right_panel"])),
        ("entries", json!({})),
        (
            "entries",
            json!({"rail": {"icon": "list", "label": "示例", "target": "right_panel"}}),
        ),
        ("mcp", json!({})),
        ("runners", json!([{"id": "executor"}])),
        (
            "file_handlers",
            json!([{"id": "preview", "label": "预览", "extensions": ["md"]}]),
        ),
        ("rich_blocks", json!(["diagram"])),
        (
            "bots",
            json!([{"id": "bot", "display_name": "Bot", "managed": true}]),
        ),
        (
            "menus",
            json!({"session": [{"id": "test", "label": "打开"}]}),
        ),
        (
            "menus",
            json!({"message": [{"id": "test", "label": "打开"}]}),
        ),
    ] {
        let mut invalid = frontend.clone();
        invalid[key] = value;
        assert!(!manifests.is_valid(&invalid), "{invalid}");
        fs::write(&path, toml::to_string(&invalid).unwrap()).unwrap();
        let host = discover(runtime(), temp.path(), [temp.path()]);
        assert!(host.snapshot("frontend").is_none(), "{invalid}");
        assert_eq!(host.discovery_issues().len(), 1);
    }

    for entry in [
        "header_actions",
        "composer_footer",
        "session_tags",
        "turn_annotations",
    ] {
        let mut invalid = frontend.clone();
        invalid["entries"][entry] = if entry == "header_actions" {
            json!([{"id": "open", "icon": "list", "label": "打开", "mode": "action"}])
        } else {
            json!(true)
        };
        assert!(!manifests.is_valid(&invalid), "{invalid}");
        fs::write(&path, toml::to_string(&invalid).unwrap()).unwrap();
        let host = discover(runtime(), temp.path(), [temp.path()]);
        assert!(host.snapshot("frontend").is_none(), "{invalid}");
        assert_eq!(host.discovery_issues().len(), 1);
    }
}

#[test]
fn webview_entry_must_be_a_file_inside_the_plugin_directory() {
    let temp = tempfile::tempdir().unwrap();
    let path = write_frontend(temp.path(), "frontend");
    let asset = path.parent().unwrap().join("dist/index.HTmL");
    fs::remove_file(&asset).unwrap();
    let host = discover(runtime(), temp.path(), [temp.path()]);
    assert!(host.snapshot("frontend").is_none());

    fs::create_dir(&asset).unwrap();
    let host = discover(runtime(), temp.path(), [temp.path()]);
    assert!(host.snapshot("frontend").is_none());

    #[cfg(unix)]
    {
        let outside = temp.path().join("frontend-other");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("index.html"), "<html></html>").unwrap();
        fs::remove_dir(&asset).unwrap();
        std::os::unix::fs::symlink(outside.join("index.html"), &asset).unwrap();
        let host = discover(runtime(), temp.path(), [temp.path()]);
        assert!(host.snapshot("frontend").is_none());
        assert_eq!(host.discovery_issues().len(), 1);
    }
}

#[tokio::test]
async fn webview_configures_title_generation_and_applies_a_plugin_runner_title() {
    let temp = tempfile::tempdir().unwrap();
    write_frontend(temp.path(), "frontend");
    let manifest = write_plugin(
        temp.path(),
        "provider",
        r#"
import json, sys
for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("event") == "host.shutdown":
        break
    if frame.get("event") == "runner.run_turn":
        p = frame["params"]
        req = p["request"]
        event = dict(type="completed", summary="会话新标题")
        if req["model"] == "broken":
            event = dict(type="failed", message="生成失败")
        print(json.dumps(dict(event="runner.turn_event", params=dict(runner_id=p["runner_id"],
            session_id=req["session_id"], request_id=req["request_id"], event=event))), flush=True)
"#,
    );
    let source = fs::read_to_string(&manifest).unwrap();
    fs::write(manifest, format!("{source}\n[[runners]]\nid='title'\n")).unwrap();
    let runtime = runtime();
    let host = discover(runtime.clone(), temp.path(), [temp.path()]);
    host.set_active_webview(Some("frontend")).unwrap();
    let call = |method: &'static str, params| host.call_webview_rpc("frontend", method, params);
    let generate = "core.generate_session_title";
    for (method, params, code) in [
        (
            "core.set_title_generation_config",
            json!({}),
            "invalid_params",
        ),
        (generate, json!({"text":"  "}), "invalid_params"),
        (
            generate,
            json!({"text":"正文","max_chars":0}),
            "invalid_params",
        ),
        (generate, json!({"text":"正文"}), "unavailable"),
        (
            generate,
            json!({"text":"正文","runner_id":"missing"}),
            "not_found",
        ),
    ] {
        assert_eq!(call(method, params).await.unwrap_err().code, code);
    }

    call("events.subscribe", json!({"topics":["controls"]}))
        .await
        .unwrap();
    let updates = runtime.subscribe();
    let mut events = host.subscribe_webview_events();
    let config = call(
        "core.set_title_generation_config",
        json!({
            "enabled":true, "runner_id":" provider.title ", "model":" m ", "thinking_level":" "
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        config,
        json!({
            "enabled":true, "runner_id":"provider.title", "model":"m", "thinking_level":null, "service_tier":null
        })
    );
    assert_eq!(
        call("core.get_title_generation_config", json!({}))
            .await
            .unwrap(),
        config
    );
    host.push_runtime_event(updates.try_recv().unwrap());
    let event = events.try_recv().unwrap();
    assert_eq!(event.event, "core.title_generation_config_updated");
    assert_eq!(event.params, config);

    host.start_plugin("provider").await.unwrap();
    let workspace = runtime
        .add_workspace(temp.path(), tether_core::AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "provider.title",
            tether_core::SessionOrigin::Local,
            "原标题",
            None,
            None,
        )
        .unwrap();
    let params = json!({"session_id":session.id,"text":"正文","apply":true});
    let result = timeout(WAIT, call(generate, params))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        result,
        json!({"title":"会话新标题","applied":true,"runner_id":"provider.title","model":"m"})
    );
    assert_eq!(
        runtime.get_session(&session.id).unwrap().unwrap().title,
        "会话新标题"
    );
    assert_eq!(
        call(generate, json!({"text":"正文","model":"broken"}))
            .await
            .unwrap_err()
            .code,
        "internal_error"
    );
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn frontend_init_rpc_and_live_events_use_the_shared_protocol() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("plugins");
    for id in ["frontend", "other"] {
        write_frontend(&root, id);
    }
    let plain_dir = root.join("plain");
    fs::create_dir(&plain_dir).unwrap();
    fs::write(
        plain_dir.join("plugin.toml"),
        "protocol_version = 3\nid = 'plain'\nname = '普通插件'\nversion = '1'\nentry = 'python3 main.py'",
    )
    .unwrap();
    let host = PluginHost::discover_in_with_settings_and_bridge(
        runtime(),
        [&root],
        PluginSettingsStore::new(
            temp.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        Arc::new(TestBridge::default()),
    );
    host.ensure_started("frontend").await.unwrap();
    assert_eq!(host.snapshot("frontend").unwrap().pid, None);
    let init = host.webview_init_payload("frontend").unwrap();
    assert_eq!(init["protocol_version"], 3);
    assert_eq!(init["plugin_id"], "frontend");
    assert_eq!(init["host_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(init["app"]["theme"], "light");
    assert_eq!(init["settings"], json!({"title": "初始标题"}));
    for dir in ["data_dir", "cache_dir"] {
        assert!(Path::new(init[dir].as_str().unwrap()).is_dir());
    }
    assert_eq!(
        host.call_webview_rpc("frontend", "core.list_workspaces", json!({}))
            .await
            .unwrap(),
        init["snapshot"]["workspaces"]
    );
    for (method, params) in [
        ("app.toast", json!({"message":"测试提示"})),
        ("bots.list", json!({})),
        ("ui.show_dialog", json!({})),
    ] {
        let namespace = if method.starts_with("bots.") {
            "bots"
        } else {
            "app"
        };
        assert_eq!(
            host.call_webview_rpc("frontend", method, params.clone())
                .await
                .unwrap(),
            json!([namespace, "frontend", method, params])
        );
    }
    assert_eq!(
        host.call_webview_rpc(
            "frontend",
            "ui.set_badge",
            json!({"target": "rail", "count": 7})
        )
        .await
        .unwrap(),
        json!({"ok": true})
    );
    assert_eq!(
        host.snapshot("frontend").unwrap().rail_badge.unwrap().count,
        7
    );
    for method in [
        "runner.turn_event",
        "mcp.register_tools",
        "mcp.register_resources",
        "mcp.tool_progress",
        "ui.render",
        "ui.set_session_notifications",
        "ui.render_patch",
    ] {
        assert_eq!(
            host.call_webview_rpc("frontend", method, Value::Null)
                .await
                .unwrap_err()
                .code,
            "forbidden",
            "{method}"
        );
    }
    for id in ["plain", "missing"] {
        assert!(host.set_active_webview(Some(id)).is_err());
        assert_eq!(host.webview_init_payload(id).unwrap_err().code, "not_found");
        assert_eq!(
            host.call_webview_rpc(id, "core.list_workspaces", json!({}))
                .await
                .unwrap_err()
                .code,
            "not_found"
        );
    }
    assert_eq!(
        host.call_webview_rpc("frontend", "webview.post_message", json!({"payload": null}))
            .await
            .unwrap_err()
            .code,
        "unavailable"
    );

    let mut events = host.subscribe_webview_events();
    host.push_runtime_event(RuntimeEvent::SessionDeleted("before".into()));
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    host.set_active_webview(Some("frontend")).unwrap();
    host.push_runtime_event(RuntimeEvent::SessionDeleted("initial".into()));
    let event = events.try_recv().unwrap();
    assert_eq!(event.plugin_id, "frontend");
    assert_eq!(event.event, "core.session_deleted");
    assert_eq!(event.params, json!({"session_id": "initial"}));

    let activity = RuntimeEvent::SessionActivity {
        session_id: "s".into(),
        request_id: "r".into(),
    };
    host.push_runtime_event(activity.clone());
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    host.call_webview_rpc(
        "frontend",
        "events.subscribe",
        json!({"topics":["session_events"]}),
    )
    .await
    .unwrap();
    host.push_runtime_event(activity);
    let received = events.try_recv().unwrap();
    assert_eq!(received.event, "core.session_activity");
    assert_eq!(received.params, json!({"session_id":"s","request_id":"r"}));

    let topics = json!({"topics": ["mcp_audit", "bots", "bots"]});
    assert_eq!(
        host.call_webview_rpc("frontend", "events.subscribe", topics)
            .await
            .unwrap(),
        json!({"topics": ["bots", "mcp_audit"]})
    );
    host.call_webview_rpc("other", "events.subscribe", json!({"topics": []}))
        .await
        .unwrap();
    host.push_runtime_event(RuntimeEvent::SessionDeleted("unsubscribed".into()));
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    host.push_bot_status(json!({"bot_id":"bot","display_name":"Bot","state": "connected"}));
    host.push_bot_audit(BotAuditEvent {
        bot_id: "bot".into(),
        tool_name: "list_sessions".into(),
        ok: true,
        summary: "测试".into(),
        timestamp_ms: 10,
    });
    let status = events.try_recv().unwrap();
    assert_eq!(status.event, "bots.status_changed");
    assert_eq!(status.params["status"]["bot_id"], "bot");
    assert_eq!(status.params["status"]["state"], "connected");
    let audit = events.try_recv().unwrap();
    assert_eq!(audit.event, "bots.mcp_audit");
    assert_eq!(audit.params["audit"]["tool_name"], "list_sessions");

    let app = PluginAppState {
        theme: PluginTheme::Dark,
        ..Default::default()
    };
    host.push_app_state(app.clone());
    host.save_plugin_settings("other", [("title".into(), json!("其他"))].into())
        .unwrap();
    host.save_plugin_settings("frontend", [("title".into(), json!("新标题"))].into())
        .unwrap();
    host.set_slot_visible("other", PluginSlot::MainView, true)
        .unwrap();
    host.set_slot_visible("frontend", PluginSlot::MainView, true)
        .unwrap();
    for (name, params) in [
        ("app.changed", json!({"app": app})),
        ("settings.updated", json!({"settings": {"title": "新标题"}})),
        (
            "ui.slot_state",
            json!({"slot": "main_view", "visible": true}),
        ),
    ] {
        let event = events.try_recv().unwrap();
        assert_eq!(
            (event.plugin_id.as_str(), event.event.as_str(), event.params),
            ("frontend", name, params)
        );
    }
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));

    use tether_plugins::PluginMotionMode::{Crisp, Lively};
    host.push_motion_mode(Crisp);
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    host.call_webview_rpc("frontend", "events.subscribe", json!({"topics":["*"]}))
        .await
        .unwrap();
    host.push_appearance(super::appearance("#0D9488"));
    host.push_motion_mode(Lively);
    host.push_update_state(json!({"phase":"idle"}));
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    host.call_webview_rpc(
        "frontend",
        "events.subscribe",
        json!({"topics":["updates"]}),
    )
    .await
    .unwrap();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    host.forward_update_events(rx);
    tx.send(json!({"phase":"available"})).unwrap();
    let update = tokio::time::timeout(std::time::Duration::from_secs(1), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(update.event, "app.update_changed");
    assert_eq!(update.params["phase"], "available");
    host.call_webview_rpc("frontend", "events.subscribe", json!({"topics":["motion"]}))
        .await
        .unwrap();
    host.push_motion_mode(Crisp);
    let motion = events.try_recv().unwrap();
    assert_eq!(motion.event, "app.motion_changed");
    assert_eq!(
        motion.params,
        json!({"motion_mode":"crisp","reduce_motion":true})
    );
    host.push_motion_mode(Crisp);
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    host.call_webview_rpc(
        "frontend",
        "events.subscribe",
        json!({"topics":["appearance"]}),
    )
    .await
    .unwrap();
    host.push_appearance(super::appearance("#123456"));
    let change = events.try_recv().unwrap();
    assert_eq!(change.event, "app.appearance_changed");
    assert_eq!(change.params, json!(super::appearance("#123456")));
    assert!(host.webview_init_payload("frontend").unwrap()["app"]
        .get("motion_mode")
        .is_none());

    host.set_active_webview(Some("other")).unwrap();
    host.push_runtime_event(RuntimeEvent::SessionDeleted("after_switch".into()));
    assert_eq!(events.try_recv().unwrap().plugin_id, "other");
    host.set_active_webview(None).unwrap();
    host.push_runtime_event(RuntimeEvent::SessionDeleted("after_close".into()));
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));

    host.set_active_webview(Some("frontend")).unwrap();
    host.set_plugin_enabled("frontend", false).unwrap();
    host.push_runtime_event(RuntimeEvent::SessionDeleted("after_disable".into()));
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    assert!(host.set_active_webview(Some("frontend")).is_err());
    assert_eq!(
        host.webview_init_payload("frontend").unwrap_err().code,
        "unavailable"
    );
    assert_eq!(
        host.call_webview_rpc("frontend", "core.list_workspaces", json!({}))
            .await
            .unwrap_err()
            .code,
        "unavailable"
    );
}

#[tokio::test]
async fn hybrid_messages_are_bidirectional_and_the_webview_owns_main_view() {
    let temp = tempfile::tempdir().unwrap();
    let path = write_frontend(temp.path(), "hybrid");
    fs::write(
        &path,
        fs::read_to_string(&path)
            .unwrap()
            .replace(
                "slots = [\"main_view\"]",
                "slots = [\"main_view\", \"right_panel\"]",
            )
            .replace(
                "subscribe = ",
                "entry = 'python3 main.py'\nactivation = 'on_demand'\nsubscribe = ",
            ),
    )
    .unwrap();
    fs::write(
        path.with_file_name("main.py"),
        r#"
import json, sys

def send(**frame):
    print(json.dumps(frame), flush=True)

def request(method, **params):
    send(id=method, method=method, params=params)
    reply = json.loads(sys.stdin.readline())
    assert reply["id"] == method, reply
    return reply

def log(message):
    send(event="app.log", params={"level":"info", "message":message})

for line in sys.stdin:
    frame = json.loads(line)
    event, params = frame["event"], frame["params"]
    if event == "host.init":
        init = params
    elif event == "host.shutdown":
        break
    elif event == "core.session_deleted":
        log("backend:" + params["session_id"])
    elif event == "webview.message":
        payload = params["payload"]
        if payload == {"check": "roundtrip"}:
            node = {"kind":"text", "key":"title", "value":"右侧面板"}
            render = request("ui.render", slot="main_view", root=node)
            patch = request("ui.render_patch", slot="main_view", key="title", node=node)
            panel = request("ui.render", slot="right_panel", root=node)
            assert panel["ok"], panel
            payload = {"init": init, "render": render["error"]["code"], "patch": patch["error"]["code"]}
        result = request("webview.post_message", payload=payload)
        assert result["ok"], result
        log("delivered:" + str(result["result"]["delivered"]))
"#,
    )
    .unwrap();
    let host = discover(runtime(), temp.path(), [temp.path()]);
    assert_eq!(host.snapshot("hybrid").unwrap().state, PluginState::Stopped);
    let mut events = host.subscribe_webview_events();
    let mut changes = host.subscribe();
    host.set_active_webview(Some("hybrid")).unwrap();
    host.call_webview_rpc("hybrid", "events.subscribe", json!({"topics": []}))
        .await
        .unwrap();
    for params in [json!({}), json!([null])] {
        assert_eq!(
            host.call_webview_rpc("hybrid", "webview.post_message", params)
                .await
                .unwrap_err()
                .code,
            "invalid_params"
        );
    }
    assert_eq!(host.snapshot("hybrid").unwrap().state, PluginState::Stopped);
    let init = host.webview_init_payload("hybrid").unwrap();
    assert_eq!(
        host.call_webview_rpc(
            "hybrid",
            "webview.post_message",
            json!({"payload": {"check": "roundtrip"}})
        )
        .await
        .unwrap(),
        json!({"ok": true})
    );
    let reply = timeout(WAIT, events.recv()).await.unwrap().unwrap();
    assert_eq!(reply.plugin_id, "hybrid");
    assert_eq!(reply.event, "webview.message");
    assert_eq!(
        reply.params,
        json!({"payload": {
            "init": init, "render": "invalid_params", "patch": "invalid_params"
        }})
    );
    let snapshot = host.snapshot("hybrid").unwrap();
    assert_eq!(snapshot.state, PluginState::Running);
    assert!(!snapshot.views.contains_key(&PluginSlot::MainView));
    assert!(snapshot.views.contains_key(&PluginSlot::RightPanel));

    host.push_runtime_event(RuntimeEvent::SessionDeleted("backend-only".into()));
    wait_change(&mut changes, "hybrid", |change| {
        matches!(change, PluginChange::Logs)
            && host
                .snapshot("hybrid")
                .unwrap()
                .logs
                .iter()
                .any(|log| log.message == "backend:backend-only")
    })
    .await;
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));

    host.set_active_webview(None).unwrap();
    host.call_webview_rpc("hybrid", "webview.post_message", json!({"payload": null}))
        .await
        .unwrap();
    wait_change(&mut changes, "hybrid", |change| {
        matches!(change, PluginChange::Logs)
            && host
                .snapshot("hybrid")
                .unwrap()
                .logs
                .iter()
                .any(|log| log.message == "delivered:False")
    })
    .await;
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    host.stop_plugin("hybrid").await.unwrap();
}

#[tokio::test]
async fn child_without_a_webview_cannot_post_to_the_active_plugin() {
    let temp = tempfile::tempdir().unwrap();
    write_frontend(temp.path(), "frontend");
    write_plugin(
        temp.path(),
        "plain",
        r#"
import json, sys

assert json.loads(sys.stdin.readline())["event"] == "host.init"
print(json.dumps({"id":1,"method":"webview.post_message","params":{"payload":"hello"}}), flush=True)
reply = json.loads(sys.stdin.readline())
assert reply["id"] == 1 and reply["error"]["code"] == "invalid_params", reply
print(json.dumps({"event":"app.log","params":{"level":"info","message":"rejected"}}), flush=True)
for line in sys.stdin:
    if json.loads(line).get("event") == "host.shutdown":
        break
"#,
    );
    let host = discover(runtime(), temp.path(), [temp.path()]);
    host.set_active_webview(Some("frontend")).unwrap();
    let mut events = host.subscribe_webview_events();
    let mut changes = host.subscribe();
    host.start_plugin("plain").await.unwrap();
    wait_change(&mut changes, "plain", |change| {
        matches!(change, PluginChange::Logs)
            && host
                .snapshot("plain")
                .unwrap()
                .logs
                .iter()
                .any(|log| log.message == "rejected")
    })
    .await;
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    host.stop_plugin("plain").await.unwrap();
}

#[test]
fn webview_message_frames_validate_payloads() {
    let frames = jsonschema::draft202012::new(
        &serde_json::from_str(include_str!(
            "../../../../schemas/plugin-protocol-v3.schema.json"
        ))
        .unwrap(),
    )
    .unwrap();
    for mut frame in [
        json!({"id": 1, "method": "webview.post_message"}),
        json!({"event": "webview.message"}),
    ] {
        assert!(!frames.is_valid(&frame));
        frame["params"] = json!({});
        assert!(!frames.is_valid(&frame));
        for payload in [Value::Null, json!(7), json!({"items": [1, 2]})] {
            frame["params"]["payload"] = payload;
            frames.validate(&frame).unwrap();
        }
    }
}

#[test]
fn preview_manifest_owns_only_its_declared_webview_slots() {
    let root = tempfile::tempdir().unwrap();
    let schema = jsonschema::draft202012::new(
        &serde_json::from_str(include_str!(
            "../../../../schemas/plugin-manifest-v3.schema.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let original: Value =
        toml::from_str(include_str!("../../../../plugins/file-preview/plugin.toml")).unwrap();
    schema.validate(&original).unwrap();
    let host = discover(runtime(), root.path(), [super::example_root()]);
    let preview = host.snapshot("file-preview").unwrap().manifest;
    assert!(preview.webview_owns(PluginSlot::RightPanel));
    assert!(preview.webview_owns(PluginSlot::CommandTab));
    assert!(!preview.webview_owns(PluginSlot::MainView));
    let dir = root.path().join("file-preview");
    fs::create_dir_all(dir.join("web")).unwrap();
    fs::write(dir.join("web/index.html"), "").unwrap();
    for slots in [
        json!(["modal"]),
        json!(["right_panel", "right_panel"]),
        json!(["main_view"]),
        json!([]),
    ] {
        let mut bad = original.clone();
        bad["webview"]["slots"] = slots;
        assert!(!schema.is_valid(&bad));
        fs::write(dir.join("plugin.toml"), toml::to_string(&bad).unwrap()).unwrap();
        assert!(!discover(runtime(), root.path(), [root.path()])
            .discovery_issues()
            .is_empty());
    }
    let mut duplicate = original.clone();
    duplicate["file_handlers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"fallback","label":"重复兜底","extensions":["*"]}));
    assert!(!schema.is_valid(&duplicate));
    fs::write(
        dir.join("plugin.toml"),
        toml::to_string(&duplicate).unwrap(),
    )
    .unwrap();
    assert!(!discover(runtime(), root.path(), [root.path()])
        .discovery_issues()
        .is_empty());
    let mut bad = original.clone();
    bad["slots"] = json!(["right_panel"]);
    assert!(!schema.is_valid(&bad));
    fs::write(dir.join("plugin.toml"), toml::to_string(&bad).unwrap()).unwrap();
    assert!(!discover(runtime(), root.path(), [root.path()])
        .discovery_issues()
        .is_empty());
    let legacy: Value = toml::from_str(FRONTEND_MANIFEST).unwrap();
    for slots in [None, Some(json!([]))] {
        let mut manifest = legacy.clone();
        if let Some(value) = slots {
            manifest["webview"]["slots"] = value;
        }
        schema.validate(&manifest).unwrap();
        let spec: tether_plugins::PluginManifest = serde_json::from_value(manifest).unwrap();
        assert!(spec.webview_owns(PluginSlot::MainView));
    }
}

#[tokio::test]
async fn file_rpc_requires_process_and_authorized_paths() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let workspace = root.join("workspace");
    let external = root.join("outside");
    fs::create_dir(&workspace).unwrap();
    fs::create_dir(&external).unwrap();
    let file = external.join("doc.md");
    fs::write(&file, "preview").unwrap();
    fs::write(external.join("img.png"), "png").unwrap();
    fs::write(root.join("secret.txt"), "private").unwrap();
    fs::write(workspace.join("ok.txt"), "ok").unwrap();
    fs::write(workspace.join("doc.html"), "ok").unwrap();
    fs::write(external.join("denied.html"), "no").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("secret.txt"), workspace.join("unsafe")).unwrap();
    let path = write_plugin(
        root,
        "files",
        r#"
import sys,json,pathlib
def rpc(name,**params):
    print(json.dumps(dict(id=name,method=name,params=params)),flush=True)
    return json.loads(sys.stdin.readline())
for line in sys.stdin:
    f=json.loads(line)
    if f.get("method")!="ui.open_file": continue
    doc=pathlib.Path(f["params"]["path"])
    root=doc.parent.parent
    assert rpc("webview.grant_html_preview",path=str(doc.parent/"denied.html"))["error"]["code"]=="forbidden"
    page=str(root/"workspace"/"doc.html")
    html=rpc("webview.grant_html_preview",path=page,draft_content="draft")
    assert html["result"][3]["workspace"] and html["result"][3]["draft_content"]=="draft"
    for extra in [dict(draft_content=None),dict(workspace=True)]:
        assert rpc("webview.grant_html_preview",path=page,**extra)["error"]["code"]=="invalid_params"
    assert rpc("webview.revoke_file_url",url="tether-plugin://files/_html/test/index.html")["ok"]
    for path in [doc,doc.parent/"img.png",root/"workspace"/"ok.txt"]:
        assert rpc("webview.grant_file_url",path=str(path))["ok"]
        assert rpc("app.quick_look",path=str(path))["ok"]
    for path in [root/"secret.txt",doc.parent/".."/"secret.txt",root/"workspace"/"unsafe",doc.parent]:
        assert not rpc("webview.grant_file_url",path=str(path))["ok"]
        assert not rpc("app.quick_look",path=str(path))["ok"]
    for method in ["webview.grant_file_url","app.quick_look"]:
        for params in [{"path":str(doc),"extra":1},{"path":None},{}]:
            assert rpc(method,**params)["error"]["code"]=="invalid_params"
    for bad in [{"url":None},{"url":"https://example.com"},{"all":True},{"url":""}]:
        assert rpc("webview.revoke_file_url",**bad)["error"]["code"]=="invalid_params"
    assert rpc("webview.revoke_file_url",url="tether-plugin://files/_file/test")["ok"]
    assert rpc("webview.revoke_file_url")["ok"]
    node={"kind":"text","key":"a","value":"test"}
    for slot in ["right_panel","command_tab"]:
        assert rpc("ui.render",slot=slot,root=node)["error"]["code"]=="invalid_params"
        assert rpc("ui.render_patch",slot=slot,key="a",node=node)["error"]["code"]=="invalid_params"
    print(json.dumps(dict(id=f["id"],ok=True,result=dict(handled=True))),flush=True)
"#,
    );
    fs::write(path.with_file_name("index.html"), "").unwrap();
    let manifest = fs::read_to_string(&path)
        .unwrap()
        .replace("settings_section", "right_panel\", \"command_tab");
    fs::write(
        path,
        format!(
            r#"{manifest}
[webview]
entry="index.html"
slots=["right_panel","command_tab"]
[[file_handlers]]
id="preview"
label="查看"
extensions=["*"]"#
        ),
    )
    .unwrap();
    let runtime = runtime();
    runtime
        .add_workspace(&workspace, tether_core::AccessMode::ReadOnly)
        .unwrap();
    let host = PluginHost::discover_in_with_settings_and_bridge(
        runtime,
        [root],
        PluginSettingsStore::new(
            root.join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        Arc::new(TestBridge::default()),
    );
    for method in [
        "webview.grant_file_url",
        "webview.revoke_file_url",
        "webview.grant_html_preview",
    ] {
        assert_eq!(
            host.call_webview_rpc("files", method, json!({"path":file}))
                .await
                .unwrap_err()
                .code,
            "forbidden"
        );
    }
    assert_eq!(
        host.call_webview_rpc("files", "app.quick_look", json!({"path":file}))
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    assert!(
        host.open_file(&file, Some("L2")).await,
        "{:?}",
        host.snapshot("files")
    );
    host.set_plugin_enabled("files", false).unwrap();
    host.set_plugin_enabled("files", true).unwrap();
    assert_eq!(
        host.call_webview_rpc("files", "app.quick_look", json!({"path":file}))
            .await
            .unwrap_err()
            .code,
        "forbidden"
    );
    host.stop_all().await;
}

#[tokio::test]
async fn bundled_preview_round_trips_file_anchor_and_layout() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("Makefile");
    fs::write(&file, "one\ntwo").unwrap();
    let host = PluginHost::discover_in_with_settings_and_bridge(
        runtime(),
        [super::example_root()],
        PluginSettingsStore::new(
            temp.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        Arc::new(TestBridge::default()),
    );
    let id = "file-preview";
    let mut events = host.subscribe_webview_events();
    host.set_active_webview(Some(id)).unwrap();
    assert!(host.open_file(&file, Some("L2C3")).await);
    for (payload, expected) in [
        (json!({"type":"ready"}), "state"),
        (json!({"type":"slot","slot":"command_tab"}), "layout"),
    ] {
        host.call_webview_rpc(id, "webview.post_message", json!({"payload":payload}))
            .await
            .unwrap();
        let message = timeout(WAIT, async {
            loop {
                let event = events.recv().await.unwrap();
                if event.event == "webview.message" && event.params["payload"]["type"] == expected {
                    break event.params["payload"].clone();
                }
            }
        })
        .await
        .unwrap();
        if expected == "state" {
            assert_eq!(message["anchor"]["column"], 3);
            assert_eq!(message["document"]["source"], "one\ntwo");
        } else {
            assert_eq!(message["slot"], "command_tab");
        }
    }
    host.stop_all().await;
}

#[tokio::test]
async fn focus_is_per_main_view_validated_and_only_explicitly_subscribed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_frontend(root, "owner");
    write_frontend(root, "watch");
    let manifest = write_plugin(
        root,
        "r",
        r#"
import sys,json
for line in sys.stdin:
    f=json.loads(line)
    if f.get("event")=="host.shutdown":break
"#,
    );
    let source = fs::read_to_string(&manifest).unwrap();
    fs::write(manifest, format!("{source}\n[[runners]]\nid='test'")).unwrap();
    let rt = runtime();
    let host = discover(rt.clone(), root, [root]);
    host.start_plugin("r").await.unwrap();
    let workspace = rt
        .add_workspace(root, tether_core::AccessMode::ReadOnly)
        .unwrap();
    let other = rt
        .add_workspace(root.join("owner"), tether_core::AccessMode::ReadOnly)
        .unwrap();
    let session = rt
        .create_session(
            &workspace.id,
            "r.test",
            tether_core::SessionOrigin::Local,
            "活动会话",
            None,
            None,
        )
        .unwrap();
    let available: Vec<_> = rt
        .runners()
        .into_iter()
        .filter(|r| r.available)
        .map(|r| r.id)
        .collect();
    let get = || host.call_webview_rpc("watch", "app.get_focus_context", json!({}));
    let report = |params| host.call_webview_rpc("owner", "app.set_view_context", params);
    host.set_active_webview(Some("watch")).unwrap();
    host.call_webview_rpc("watch", "events.subscribe", json!({"topics":["*"]}))
        .await
        .unwrap();
    let mut events = host.subscribe_webview_events();
    let mut app = PluginAppState {
        active_view: Some("command".into()),
        active_workspace_id: Some(workspace.id.clone()),
        ..Default::default()
    };
    host.push_app_state(app.clone());
    assert_eq!(
        get().await.unwrap(),
        json!({"view":"command","workspace_id":workspace.id,"session_id":null,"runner_ids":available})
    );
    assert_eq!(events.try_recv().unwrap().event, "app.changed");
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    host.call_webview_rpc("watch", "events.subscribe", json!({"topics":["focus"]}))
        .await
        .unwrap();
    app.active_session_id = Some(session.id.clone());
    host.push_app_state(app.clone());
    assert_eq!(events.try_recv().unwrap().event, "app.changed");
    let event = events.try_recv().unwrap();
    assert_eq!(event.event, "app.focus_changed");
    assert_eq!(
        event.params,
        json!({"view":"command","session_id":session.id,"workspace_id":workspace.id,"runner_ids":available})
    );
    assert_eq!(get().await.unwrap(), event.params);
    let projected = host
        .call_webview_rpc("watch", "app.get_view_scope", json!({}))
        .await
        .unwrap();
    assert_eq!(
        projected,
        json!({"view":"command","workspace_id":workspace.id,"scope_id":session.id,"session_ids":[session.id],"artifact_paths":[]})
    );
    for invalid in [
        json!({"workspace_id":"gone"}),
        json!({"session_id":"gone"}),
        json!({"workspace_id":other.id,"session_id":session.id}),
    ] {
        assert!(report(invalid).await.is_err());
    }
    let ctx = json!({"workspace_id":other.id,"runner_ids":["r.test"]});
    report(ctx.clone()).await.unwrap();
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    app.active_view = Some("plugin:owner".into());
    host.push_app_state(app.clone());
    assert_eq!(events.try_recv().unwrap().event, "app.changed");
    let changed = events.try_recv().unwrap();
    assert_eq!(
        changed.params,
        json!({"view":"plugin:owner","workspace_id":other.id,"session_id":null,"runner_ids":["r.test"]})
    );
    report(ctx.clone()).await.unwrap();
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    for view in ["settings", "plugins", "bot_web", "plugin:watch"] {
        host.push_app_state(PluginAppState {
            active_view: Some(view.into()),
            ..app.clone()
        });
        assert_eq!(
            get().await.unwrap(),
            json!({"view":view,"workspace_id":null,"session_id":null,"runner_ids":[]})
        );
    }
    host.push_app_state(app);
    assert_eq!(get().await.unwrap(), changed.params);
    host.set_plugin_enabled("owner", false).unwrap();
    assert!(get().await.unwrap()["workspace_id"].is_null());
    host.set_plugin_enabled("owner", true).unwrap();
    assert!(get().await.unwrap()["runner_ids"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn focus_forgets_deleted_session_and_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_frontend(root, "owner");
    write_frontend(root, "inactive");
    let rt = Arc::new(
        tether_core::TetherRuntime::with_default_runners(
            tether_core::SqliteStore::open_in_memory().unwrap(),
        )
        .unwrap(),
    );
    let workspace = rt
        .add_workspace(root, tether_core::AccessMode::ReadOnly)
        .unwrap();
    let make_session = || {
        rt.create_session(
            &workspace.id,
            "codex",
            tether_core::SessionOrigin::Local,
            "焦点",
            None,
            None,
        )
        .unwrap()
    };
    let session = make_session();
    let second = make_session();
    let host = discover(rt.clone(), root, [root]);
    host.set_active_webview(Some("owner")).unwrap();
    host.call_webview_rpc("owner", "events.subscribe", json!({"topics":["focus"]}))
        .await
        .unwrap();
    for (plugin, id) in [("owner", &session.id), ("inactive", &second.id)] {
        host.call_webview_rpc(plugin, "app.set_view_context", json!({"session_id":id}))
            .await
            .unwrap();
    }
    let app = PluginAppState {
        active_view: Some("plugin:owner".into()),
        active_workspace_id: Some(workspace.id.clone()),
        active_session_id: Some(session.id.clone()),
        ..Default::default()
    };
    host.push_app_state(app.clone());
    let mut events = host.subscribe_webview_events();
    let changes = rt.subscribe();
    let get = || host.call_webview_rpc("owner", "app.get_focus_context", json!({}));
    rt.delete_session(&session.id).unwrap();
    host.push_runtime_event(changes.recv_timeout(WAIT).unwrap());
    let cleared = get().await.unwrap();
    assert_eq!(cleared["workspace_id"], workspace.id);
    assert!(cleared["session_id"].is_null());
    let event = events.try_recv().unwrap();
    assert_eq!(event.event, "app.focus_changed");
    assert_eq!(event.params, cleared);
    host.call_webview_rpc(
        "owner",
        "app.set_view_context",
        json!({"session_id":second.id}),
    )
    .await
    .unwrap();
    assert_eq!(events.try_recv().unwrap().params["session_id"], second.id);
    rt.remove_workspace(&workspace.id).unwrap();
    host.push_runtime_event(changes.recv_timeout(WAIT).unwrap());
    let cleared = get().await.unwrap();
    assert!(cleared["workspace_id"].is_null() && cleared["session_id"].is_null());
    assert_eq!(events.try_recv().unwrap().params, cleared);
    for view in ["plugin:inactive", "command"] {
        host.push_app_state(PluginAppState {
            active_view: Some(view.into()),
            ..app.clone()
        });
        let focus = get().await.unwrap();
        assert!(focus["workspace_id"].is_null() && focus["session_id"].is_null());
    }
    host.stop_all().await;
}

#[tokio::test]
async fn scope_filters_artifacts_and_expires_on_context_and_source_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    write_frontend(&root, "owner");
    write_frontend(&root, "watch");
    let db = root.join("test.sqlite");
    let rt = Arc::new(
        tether_core::TetherRuntime::with_default_runners(
            tether_core::SqliteStore::open(&db).unwrap(),
        )
        .unwrap(),
    );
    let w = rt
        .add_workspace(root.join("watch"), tether_core::AccessMode::ReadOnly)
        .unwrap();
    let session = rt
        .create_session(
            &w.id,
            "codex",
            tether_core::SessionOrigin::Local,
            "测试",
            None,
            None,
        )
        .unwrap();
    let workspace = w.path.join("dist/index.HTmL");
    let data = root.join("plugin-data/owner");
    fs::create_dir_all(&data).unwrap();
    let own = data.join("own.html");
    let image = root.join("image.png");
    let secret = root.join("secret.txt");
    for p in [&own, &image, &secret] {
        fs::write(p, "test").unwrap();
    }
    tether_core::SqliteStore::open(&db)
        .unwrap()
        .append_event(&tether_core::SessionEvent {
            id: "attachment".into(),
            session_id: session.id.clone(),
            timestamp_ms: 1,
            request_id: None,
            kind: tether_core::SessionEventKind::Prompt {
                sender: "user".into(),
                text: secret.display().to_string(),
                images: vec![tether_core::ImageAttachment {
                    path: image.clone(),
                    mime_type: "image/png".into(),
                    name: None,
                }],
            },
        })
        .unwrap();
    let host = PluginHost::discover_in_with_settings_and_bridge(
        rt.clone(),
        [&root],
        PluginSettingsStore::new(
            root.join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        Arc::new(TestBridge::default()),
    );
    let get = || host.call_webview_rpc("watch", "app.get_view_scope", json!({}));
    let set = |params| host.call_webview_rpc("owner", "app.set_view_scope", params);
    let quick =
        |path: &Path| host.call_webview_rpc("watch", "app.quick_look", json!({"path":path}));
    host.set_active_webview(Some("watch")).unwrap();
    let app = PluginAppState {
        active_view: Some("plugin:owner".into()),
        ..Default::default()
    };
    host.push_app_state(app.clone());
    let mut events = host.subscribe_webview_events();
    host.call_webview_rpc("watch", "events.subscribe", json!({"topics":["*"]}))
        .await
        .unwrap();
    assert!(set(json!({"view":"command"})).await.is_err());
    set(json!({"scope_id":"topic:a","workspace_id":w.id,"session_ids":[session.id,session.id,"gone"],"artifact_paths":[secret,workspace,own,image,image,"relative",root]})).await.unwrap();
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    assert_eq!(
        get().await.unwrap(),
        json!({"view":"plugin:owner","scope_id":"topic:a","workspace_id":w.id,"session_ids":[session.id],"artifact_paths":[workspace,own,image]})
    );
    assert!(host.snapshot("owner").unwrap().view_context.is_none());
    set(json!({"scope_id":"topic:a","workspace_id":w.id,"session_ids":[session.id],"artifact_paths":[workspace,own]})).await.unwrap();
    quick(&image).await.unwrap();
    quick(&own).await.unwrap();
    assert_eq!(quick(&secret).await.unwrap_err().code, "forbidden");
    host.push_app_state(PluginAppState::default());
    assert_eq!(quick(&own).await.unwrap_err().code, "forbidden");
    host.push_app_state(app);
    host.call_webview_rpc(
        "watch",
        "events.subscribe",
        json!({"topics":["view_scope"]}),
    )
    .await
    .unwrap();
    let mut events = host.subscribe_webview_events();
    let changes = rt.subscribe();
    rt.delete_session(&session.id).unwrap();
    host.push_runtime_event(changes.recv_timeout(WAIT).unwrap());
    let event = events.try_recv().unwrap();
    assert_eq!(event.event, "app.view_scope_changed");
    assert_eq!(event.params["artifact_paths"], json!([workspace, own]));
    assert_eq!(quick(&image).await.unwrap_err().code, "forbidden");
    set(json!({"scope_id":"topic:b"})).await.unwrap();
    assert_eq!(quick(&own).await.unwrap_err().code, "forbidden");
    set(json!({"workspace_id":w.id,"artifact_paths":[own]}))
        .await
        .unwrap();
    rt.remove_workspace(&w.id).unwrap();
    host.push_runtime_event(changes.recv_timeout(WAIT).unwrap());
    assert_eq!(quick(&own).await.unwrap_err().code, "forbidden");
    set(json!({"artifact_paths":[own]})).await.unwrap();
    host.set_plugin_enabled("owner", false).unwrap();
    assert_eq!(quick(&own).await.unwrap_err().code, "forbidden");
}
