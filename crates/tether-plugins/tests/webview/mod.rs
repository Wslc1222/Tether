use super::{discover, runtime, wait_change, write_plugin, TestBridge, WAIT};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use tether_core::{brain_tools::BrainAuditEvent, RuntimeEvent};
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
            "brains",
            json!([{"id": "brain", "display_name": "大脑", "managed": true}]),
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
        ("brains.list", json!({})),
        ("ui.show_dialog", json!({})),
    ] {
        let namespace = if method.starts_with("brains.") {
            "brains"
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

    let topics = json!({"topics": ["mcp_audit", "brains", "brains"]});
    assert_eq!(
        host.call_webview_rpc("frontend", "events.subscribe", topics)
            .await
            .unwrap(),
        json!({"topics": ["brains", "mcp_audit"]})
    );
    host.call_webview_rpc("other", "events.subscribe", json!({"topics": []}))
        .await
        .unwrap();
    host.push_runtime_event(RuntimeEvent::SessionDeleted("unsubscribed".into()));
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    host.push_brain_status(json!({"state": "connected"}));
    host.push_brain_audit(BrainAuditEvent {
        brain_id: "brain".into(),
        tool_name: "list_sessions".into(),
        ok: true,
        summary: "测试".into(),
        timestamp_ms: 10,
    });
    let status = events.try_recv().unwrap();
    assert_eq!(status.event, "brains.status_changed");
    assert_eq!(status.params["status"]["state"], "connected");
    let audit = events.try_recv().unwrap();
    assert_eq!(audit.event, "brains.mcp_audit");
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
    host.push_motion_mode(Lively);
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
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
