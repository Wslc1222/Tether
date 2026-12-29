use super::*;
use serde_json::Value;
use tether_plugins::settings::{MemorySecretStore, PluginSettingsStore};

// 从测试驱动真实 NDJSON 子进程，按响应截取此前收到的事件。
const PROBE: &str = r#"
import json, sys
events=[]
for line in sys.stdin:
    f=json.loads(line)
    event=f.get("event")
    if event=="host.shutdown": break
    if event=="ui.action" and f["params"]["source"]=="probe":
        method=f["params"]["action_id"]
        if method=="crash": sys.exit(3)
        print(json.dumps(dict(id=1,method=method,params=f["params"]["payload"])),flush=True)
    elif "ok" in f:
        with open("result.json","w") as out: json.dump(dict(f,events=events),out)
        events=[]
        print(json.dumps(dict(event="app.log",params=dict(level="info",message="ready"))),flush=True)
    elif event!="host.init": events.append(f)
"#;
fn probe(root: &Path, id: &str, options: &str) {
    let path = write_plugin(root, id, PROBE);
    let s = fs::read_to_string(&path).unwrap();
    fs::write(
        path,
        format!("{}\n{}", s.split("slots =").next().unwrap(), options),
    )
    .unwrap();
}

async fn call(host: &PluginHost, id: &str, method: &str, params: Value) -> Value {
    let mut changes = host.subscribe();
    host.dispatch_action_from(id, method, params, "probe", None)
        .await
        .unwrap();
    wait_change(&mut changes, id, |c| *c == PluginChange::Logs).await;
    let path = host
        .snapshot(id)
        .unwrap()
        .manifest_path
        .with_file_name("result.json");
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}
fn events<'a>(reply: &'a Value, name: &'a str) -> impl Iterator<Item = &'a Value> {
    reply["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(move |f| f["event"] == name)
        .map(|f| &f["params"])
}
const BRIDGE: &str = "remote_surface=true\nsubscribe=['plugins']";

#[tokio::test]
async fn remote_summary_reports_background_view_context_and_invalidation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    probe(root, "bridge", BRIDGE);
    probe(
        root,
        "owner",
        r#"
popover_header=false
panel_header=false
slots=["main_view","right_panel"]
[entries.rail]
icon="blocks"
label="项目"
target="main_view"
context_actions=true
"#,
    );
    let runtime = Arc::new(
        TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap(),
    );
    let workspace = runtime
        .add_workspace(root, tether_core::AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "codex",
            tether_core::SessionOrigin::Local,
            "后台会话",
            None,
            None,
        )
        .unwrap();
    let host = discover(runtime.clone(), root, [root]);
    host.start_enabled_plugins().await;
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let check = |reply: Value, change: &str, expected: Value| {
        let summary = reply["result"]["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == "owner")
            .unwrap();
        assert_eq!(summary["view_context"], expected);
        assert_eq!(summary["popover_header"], false);
        assert_eq!(summary["panel_header"], false);
        let event = events(&reply, "plugins.changed")
            .find(|e| e["plugin_id"] == "owner" && e["change"] == change)
            .unwrap();
        assert_eq!(event["plugin"], *summary);
        validator
            .validate(&json!({"event":"plugins.changed","params":event}))
            .unwrap();
    };
    let list = || call(&host, "bridge", "plugins.list", json!({}));
    for params in [
        json!({"target":"rail","tone":"bot"}),
        json!({"target":"rail","tooltip":" "}),
    ] {
        assert_eq!(
            call(&host, "owner", "ui.set_badge", params).await["ok"],
            false
        );
    }
    for params in [
        json!({"target":"rail","dot":true,"tone":"success","tooltip":"已连接"}),
        json!({"target":"header","action_id":"sync","count":2,"tone":"warning","tooltip":"待同步"}),
    ] {
        assert_eq!(
            call(&host, "owner", "ui.set_badge", params.clone()).await["ok"],
            true
        );
        let reply = list().await;
        let summary = &events(&reply, "plugins.changed")
            .find(|e| e["change"] == "badge")
            .unwrap()["plugin"];
        assert_eq!(
            summary["rail_badge"],
            json!({"dot":true,"count":0,"tone":"success","tooltip":"已连接"})
        );
        if params["target"] == "header" {
            assert_eq!(
                summary["header_badges"]["sync"],
                json!({"dot":false,"count":2,"tone":"warning","tooltip":"待同步"})
            );
        }
        check(reply, "badge", Value::Null);
    }
    let changes = runtime.subscribe();
    let reply = call(
        &host,
        "owner",
        "app.set_view_context",
        json!({"session_id":session.id,"runner_ids":["local"]}),
    )
    .await;
    assert_eq!(reply["ok"], true);
    let mut context = json!({"view":"plugin:owner","workspace_id":workspace.id,"session_id":session.id,"runner_ids":["local"]});
    check(list().await, "view_context", context.clone());
    runtime.delete_session(&session.id).unwrap();
    host.push_runtime_event(changes.recv_timeout(WAIT).unwrap());
    context["session_id"] = Value::Null;
    check(list().await, "view_context", context.clone());
    runtime.remove_workspace(&workspace.id).unwrap();
    host.push_runtime_event(changes.recv_timeout(WAIT).unwrap());
    context["workspace_id"] = Value::Null;
    check(list().await, "view_context", context);
    host.set_plugin_enabled("owner", false).unwrap();
    check(list().await, "enabled", Value::Null);
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn shared_visibility_patch_overlay_and_crash_cleanup() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    probe(root, "bridge", BRIDGE);
    probe(
        root,
        "target",
        "activation='on_demand'\nsubscribe=['plugins']\nslots=['settings_section','modal']",
    );
    probe(root, "wild", "remote_surface=true\nsubscribe=['*']");
    let host = PluginHost::discover_in_with_settings_and_bridge(
        runtime(),
        [root],
        PluginSettingsStore::new(
            root.join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        Arc::new(TestBridge::default()),
    );
    host.start_enabled_plugins().await;
    assert_eq!(host.snapshot("target").unwrap().state, PluginState::Stopped);
    for (surface, visible) in [("a", true), ("b", true), ("a", false)] {
        let reply=call(&host,"bridge","plugins.set_slot_visible",json!({"plugin_id":"target","slot":"settings_section","visible":visible,"surface_id":surface})).await;
        assert_eq!(
            reply["result"],
            json!({"visible":visible,"merged_visible":true}),
            "{reply}"
        );
    }
    let reply = call(&host, "target", "plugins.list", json!({})).await;
    assert_eq!(reply["error"]["code"], "forbidden");
    assert_eq!(
        events(&reply, "ui.slot_state").collect::<Vec<_>>(),
        [&json!({"slot":"settings_section","visible":true})]
    );
    assert_eq!(events(&reply, "plugins.changed").count(), 0);
    let node = json!({"kind":"text","key":"a","value":"old"});
    let patch = json!({"kind":"text","key":"a","value":"new"});
    for (method, params) in [
        ("ui.render", json!({"slot":"settings_section","root":node})),
        (
            "ui.render_patch",
            json!({"slot":"settings_section","key":"a","node":patch}),
        ),
        ("ui.set_modal", json!({"open":true})),
    ] {
        let reply = call(&host, "target", method, params).await;
        assert_eq!(reply["ok"], true, "{reply}");
        if method == "ui.set_modal" {
            assert_eq!(reply["result"][0], "app");
        }
    }
    let reply = call(
        &host,
        "bridge",
        "plugins.get_views",
        json!({"plugin_id":"target"}),
    )
    .await;
    assert_eq!(reply["result"]["views"]["settings_section"], patch);
    assert_eq!(
        events(&reply, "plugins.view_updated").collect::<Vec<_>>(),
        [&json!({"plugin_id":"target","slot":"settings_section","root":node})]
    );
    assert_eq!(
        events(&reply, "plugins.view_patched").next().unwrap()["node"],
        patch
    );
    assert_eq!(events(&reply, "plugins.surface_event").count(), 0);
    let reply = call(
        &host,
        "target",
        "ui.show_dialog",
        json!({"title":"来自桌面"}),
    )
    .await;
    assert_eq!(reply["result"][0], "app");
    let reply = call(&host, "wild", "plugins.list", json!({})).await;
    assert!(reply["events"].as_array().unwrap().is_empty());
    host.set_slot_visible("target", PluginSlot::SettingsSection, true)
        .unwrap();
    let reply = call(&host, "target", "ui.set_modal", json!({"open":false})).await;
    assert_eq!(reply["result"][0], "app");
    host.set_slot_visible("target", PluginSlot::SettingsSection, false)
        .unwrap();
    let mut changes = host.subscribe();
    host.dispatch_action_from("bridge", "crash", Value::Null, "probe", None)
        .await
        .unwrap();
    wait_change(&mut changes, "bridge", |c| {
        matches!(c, PluginChange::State(PluginState::Crashed { .. }))
    })
    .await;
    let reply = call(&host, "target", "plugins.list", json!({})).await;
    assert_eq!(
        events(&reply, "ui.slot_state").collect::<Vec<_>>(),
        [&json!({"slot":"settings_section","visible":false})]
    );
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn webview_topics_delivery_secrets_and_stop_cleanup() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    probe(root, "bridge", BRIDGE);
    probe(
        root,
        "target",
        r#"
slots=["main_view"]
[entries.rail]
icon='list'
label='test'
target='main_view'
sidebar_mode='none'
[webview]
entry="index.html"
[[settings]]
key="token"
label="密钥"
kind="text"
secret=true
"#,
    );
    fs::write(root.join("target/index.html"), "hello").unwrap();
    let host = discover(runtime(), root, [root]);
    assert!(
        host.discovery_issues().is_empty(),
        "{:?}",
        host.discovery_issues()
    );
    host.save_plugin_settings("target", [("token".into(), json!("dont-forward"))].into())
        .unwrap();
    host.start_enabled_plugins().await;
    let mut desktop = host.subscribe_webview_events();
    host.set_active_webview(Some("target")).unwrap();
    host.call_webview_rpc("target", "events.subscribe", json!({"topics":["runners"]}))
        .await
        .unwrap();
    for surface in ["a", "b"] {
        let reply = call(
            &host,
            "bridge",
            "plugins.webview_activate",
            json!({"plugin_id":"target","surface_id":surface}),
        )
        .await;
        assert_eq!(reply["ok"], true);
    }
    let reply = call(&host, "bridge", "plugins.list", json!({})).await;
    assert!(!reply.to_string().contains("dont-forward"));
    assert!(!reply.to_string().contains("settings_values"));
    assert_eq!(reply["result"]["plugins"].as_array().unwrap().len(), 2);
    let reply = call(
        &host,
        "bridge",
        "plugins.webview_init",
        json!({"plugin_id":"target"}),
    )
    .await;
    assert_eq!(reply["result"]["settings"], json!({}));
    let reply=call(&host,"bridge","plugins.webview_rpc",json!({"plugin_id":"target","surface_id":"a","method":"events.subscribe","params":{"topics":["runners"]}})).await;
    assert_eq!(reply["ok"], true);
    host.push_runners_updated(vec![]);
    assert_eq!(desktop.try_recv().unwrap().event, "core.runners_updated");
    host.set_active_webview(None).unwrap();
    host.save_plugin_settings("target", [("token".into(), json!("new-secret"))].into())
        .unwrap();
    let reply = call(
        &host,
        "target",
        "webview.post_message",
        json!({"payload":12}),
    )
    .await;
    assert_eq!(reply["result"]["delivered"], true);
    let reply = call(&host, "bridge", "plugins.list", json!({})).await;
    let web: Vec<_> = events(&reply, "plugins.webview_event").collect();
    assert_eq!(web.len(), 5, "{reply}");
    assert_eq!(web[0]["surface_id"], "a");
    assert_eq!(web[0]["event"], "core.runners_updated");
    assert_eq!(web[1]["params"]["settings"], json!({}));
    assert_eq!(web[3]["params"]["payload"], 12);
    assert_eq!(web[4]["surface_id"], "b");
    let mut changes = host.subscribe();
    let reply=call(&host,"bridge","plugins.dispatch_action",json!({"plugin_id":"target","action_id":"webview.grant_html_preview","source":"probe","surface_id":"a","payload":{"path":root.join("target/index.html")}})).await;
    assert_eq!(reply["ok"], true);
    wait_change(&mut changes, "target", |c| *c == PluginChange::Logs).await;
    let result: Value =
        serde_json::from_slice(&fs::read(root.join("target/result.json")).unwrap()).unwrap();
    assert_eq!(result["error"]["code"], "unavailable");
    let preview =
        json!({"payload":{"items":[{"url":"tether-plugin://target/_html/test/index.html"}]}});
    let reply = call(&host, "target", "webview.post_message", preview).await;
    assert_eq!(reply["result"]["delivered"], false);
    let reply = call(&host, "bridge", "plugins.list", json!({})).await;
    assert_eq!(events(&reply, "plugins.webview_event").count(), 0);
    host.stop_plugin("bridge").await.unwrap();
    host.start_plugin("bridge").await.unwrap();
    let reply = call(
        &host,
        "target",
        "webview.post_message",
        json!({"payload":13}),
    )
    .await;
    assert_eq!(reply["result"]["delivered"], false);
    assert!(host.stop_all().await.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn asset_and_image_boundaries() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    probe(root, "bridge", BRIDGE);
    probe(
        root,
        "target",
        "slots=['main_view','settings_section']\n[entries.rail]
icon='list'
label='test'
target='main_view'
sidebar_mode='none'
[webview]\nentry='index.html'",
    );
    let dir = root.join("target");
    fs::write(dir.join("index.html"), "<html>").unwrap();
    let outside = root.join("outside.gif");
    fs::write(&outside, b"GIF89a").unwrap();
    symlink(&outside, dir.join("link.gif")).unwrap();
    let rt = runtime();
    let workspace = rt
        .add_workspace(&dir, tether_core::AccessMode::ReadOnly)
        .unwrap();
    let host = discover(rt, root, [root]);
    host.start_enabled_plugins().await;
    let reply = call(
        &host,
        "bridge",
        "plugins.set_context",
        json!({"active_workspace_id":workspace.id}),
    )
    .await;
    assert_eq!(reply["ok"], true);
    for (method, path) in [
        ("plugins.read_asset", "../outside.gif"),
        ("plugins.read_asset", "link.gif"),
        ("plugins.read_local_image", "link.gif"),
        ("plugins.read_local_image", "../outside.gif"),
    ] {
        let reply = call(
            &host,
            "bridge",
            method,
            json!({"plugin_id":"target","path":path}),
        )
        .await;
        assert_eq!(reply["error"]["code"], "forbidden", "{reply}");
    }
    let owned = root.join("plugin-data/bridge/preview.gif");
    fs::write(&owned, b"GIF89a").unwrap();
    let owned = owned.canonicalize().unwrap();
    let report = call(
        &host,
        "target",
        "app.set_view_scope",
        json!({"artifact_paths":[owned]}),
    )
    .await;
    assert_eq!(report["ok"], true);
    host.push_app_state(tether_plugins::PluginAppState {
        active_view: Some("plugin:target".into()),
        active_workspace_id: Some(workspace.id.clone()),
        ..Default::default()
    });
    // target 不能凭上报授予自己其他插件数据目录中的文件。
    let scope = call(&host, "target", "app.get_view_scope", json!({})).await;
    assert_eq!(scope["result"]["artifact_paths"], json!([]));
    let owned = root.join("plugin-data/target/preview.gif");
    fs::write(&owned, b"GIF89a").unwrap();
    let owned = owned.canonicalize().unwrap();
    let report = call(
        &host,
        "target",
        "app.set_view_scope",
        json!({"artifact_paths":[owned]}),
    )
    .await;
    assert_eq!(report["ok"], true);
    let request = json!({"plugin_id":"bridge","path":owned});
    let reply = call(&host, "bridge", "plugins.read_local_image", request.clone()).await;
    assert_eq!(reply["ok"], true, "{reply}");
    let summaries = call(&host, "bridge", "plugins.list", json!({})).await;
    assert!(!summaries["result"].to_string().contains("artifact_paths"));
    call(&host, "target", "app.set_view_scope", json!({})).await;
    let reply = call(&host, "bridge", "plugins.read_local_image", request).await;
    assert_eq!(reply["error"]["code"], "forbidden");
    let reply = call(
        &host,
        "bridge",
        "plugins.read_asset",
        json!({"plugin_id":"target","path":"index.html"}),
    )
    .await;
    assert_eq!(reply["result"]["mime_type"], "text/html");
    call(
        &host,
        "target",
        "ui.render",
        json!({"slot":"settings_section","root":{"kind":"image","path":outside}}),
    )
    .await;
    let reply = call(
        &host,
        "bridge",
        "plugins.read_local_image",
        json!({"plugin_id":"target","path":outside}),
    )
    .await;
    assert_eq!(reply["result"]["mime_type"], "image/gif", "{reply}");
    assert!(host.stop_all().await.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn remote_avatar_images_require_a_current_reference_and_safe_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    probe(root, "bridge", BRIDGE);
    probe(root, "target", "slots=['settings_section']");
    let dir = root.join("target");
    let rt = runtime();
    let ws = rt
        .add_workspace(&dir, tether_core::AccessMode::ReadOnly)
        .unwrap();
    let host = discover(rt, root, [root]);
    host.start_enabled_plugins().await;
    call(
        &host,
        "bridge",
        "plugins.set_context",
        json!({"active_workspace_id":ws.id}),
    )
    .await;
    let paths = [
        "node", "sender", "editor", "composer", "legacy", "block", "custom",
    ]
    .map(|id| root.join(format!("{id}.png")));
    for file in &paths {
        fs::write(file, b"GIF89a").unwrap();
    }
    let link = dir.join("escape.gif");
    let outside = root.join("outside.gif");
    fs::write(&outside, b"GIF89a").unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    std::os::unix::fs::symlink(root, dir.join("escape-dir")).unwrap();
    let nested = dir.join("escape-dir/outside.gif");
    let invalid = root.join("not-an-image.png");
    let large = root.join("large.gif");
    fs::write(&invalid, b"text").unwrap();
    fs::write(&large, b"GIF89a").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&large)
        .unwrap()
        .set_len((10 << 20) + 1)
        .unwrap();
    let tree = json!({"kind":"column","children":[
        {"kind":"avatar","name":"头像","src":paths[0]},
        {"kind":"chat_message","role":"user","images":[{"path":paths[4]}]},
        {"kind":"chat_message","role":"user","blocks":[{"kind":"images","items":[{"path":paths[5]}]},
            {"kind":"custom","node":{"kind":"avatar","name":"用户","src":paths[6]}}]},
        {"kind":"chat_message","role":"assistant","sender":{"name":"发送者","avatar_src":paths[1]}},
        {"kind":"textarea","action_id":"edit","value":"","completions":[{"trigger":"@",
            "items":[{"label":"成员","value":"one","avatar_src":paths[2]}]}]},
        {"kind":"chat_composer","input_key":"draft","action_id":"send","value":"","completions":[
            {"trigger":"@","items":[{"label":"成员","value":"two","avatar_src":paths[3]}]}]},
        {"kind":"avatar","name":"链接","src":link},
        {"kind":"avatar","name":"越界","src":"../outside.gif"},
        {"kind":"avatar","name":"目录链接","src":nested},
        {"kind":"avatar","name":"文本","src":invalid},
        {"kind":"avatar","name":"过大","src":large}
    ]});
    let render = |tree: Value| {
        call(
            &host,
            "target",
            "ui.render",
            json!({"slot":"settings_section","root":tree}),
        )
    };
    let read = |path: &Path| {
        call(
            &host,
            "bridge",
            "plugins.read_local_image",
            json!({"plugin_id":"target","path":path}),
        )
    };
    assert_eq!(read(&paths[0]).await["error"]["code"], "forbidden");
    let result = render(tree).await;
    assert_eq!(result["ok"], true, "{result}");
    for path in &paths {
        let reply = read(path).await;
        assert_eq!(reply["result"]["mime_type"], "image/gif", "{reply}");
    }
    for path in [
        &link,
        &nested,
        &outside,
        &large,
        Path::new("escape.gif"),
        Path::new("../outside.gif"),
    ] {
        assert_eq!(read(path).await["error"]["code"], "forbidden");
    }
    assert_eq!(read(&invalid).await["error"]["code"], "invalid_params");
    render(json!({"kind":"text","value":"已移除"})).await;
    assert_eq!(read(&paths[0]).await["error"]["code"], "forbidden");
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn action_origin_controls_panel_dialog_and_large_image_delivery() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    probe(root, "bridge", BRIDGE);
    probe(root,"target","slots=['main_view','right_panel']\n[entries.rail]\nicon='list'\nlabel='测试'\ntarget='main_view'\nsidebar_mode='none'");
    probe(root,"disabled","slots=['main_view']\n[entries.rail]\nicon='list'\nlabel='停用'\ntarget='main_view'\nsidebar_mode='none'");
    fs::write(root.join("target/main script.py"),r#"
import sys,json
def request(method,**params):
    print(json.dumps(dict(id=1,method=method,params=params)),flush=True)
    for line in sys.stdin:
        frame=json.loads(line)
        if 'ok' in frame: return frame.get('result',frame.get('error'))
for line in sys.stdin:
    f=json.loads(line)
    if f.get('event')=='host.shutdown': break
    if f.get('event')!='ui.action': continue
    p=f['params']
    if p['action_id']=='inspect':
        result=p
    elif p['action_id']=='toggle':
        before=request('app.get_state')
        opening=not before['right_panel']['open']
        request('ui.set_right_panel',open=opening,mode='docked')
        result=request('app.get_state')
    elif p['action_id']=='image':
        result=len(p['payload']['images'][0]['data_base64'])
    elif p['action_id']=='invalid':
        result=request('ui.show_dialog',dialog=p['payload'] or {'oops':True})
    elif p['action_id']=='navigate':
        result=request('app.navigate',**p['payload'])
    else:
        result=request('ui.show_dialog',dialog={'title':'测试表单','fields':[]})
    print(json.dumps(dict(event='app.log',params=dict(level='info',message=json.dumps(result)))),flush=True)
"#).unwrap();
    let host = discover(runtime(), root, [root]);
    host.set_plugin_enabled("disabled", false).unwrap();
    host.start_enabled_plugins().await;
    let action = async |name: &str, surface: &str, payload: Value| {
        let reply = call(
            &host,
            "bridge",
            "plugins.dispatch_action",
            json!({"plugin_id":"target","action_id":name,"surface_id":surface,"payload":payload}),
        )
        .await;
        assert_eq!(reply["ok"], true, "{reply}");
    };
    let result = async |mut changes: broadcast::Receiver<PluginHostEvent>| {
        wait_change(&mut changes, "target", |change| {
            *change == PluginChange::Logs
        })
        .await;
        serde_json::from_str::<Value>(
            &host
                .snapshot("target")
                .unwrap()
                .logs
                .back()
                .unwrap()
                .message,
        )
        .unwrap()
    };
    // 不提供 surface_id 仍是远端。伪造请求和载荷来源不能改变设备标记。
    let changes = host.subscribe();
    let reply = call(
        &host,
        "bridge",
        "plugins.dispatch_action",
        json!({
            "plugin_id":"target", "action_id":"inspect", "source":"desktop", "slot":"right_panel",
            "origin":"desktop", "payload":{"origin":"desktop", "value":42}
        }),
    )
    .await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(
        result(changes).await,
        json!({
            "action_id":"inspect", "source":"desktop", "slot":"right_panel",
            "origin":"remote", "payload":{"origin":"remote","value":42}
        })
    );

    // 同一插件交错接收不同设备的事件，标量载荷不改变形态。
    let changes = host.subscribe();
    host.dispatch_action_from(
        "target",
        "inspect",
        json!("value"),
        "slot",
        Some(PluginSlot::RightPanel),
    )
    .await
    .unwrap();
    assert_eq!(
        result(changes).await,
        json!({
            "action_id":"inspect", "source":"slot", "slot":"right_panel",
            "origin":"desktop", "payload":"value"
        })
    );
    let changes = host.subscribe();
    action("inspect", "a", json!({"id":7})).await;
    assert_eq!(
        result(changes).await,
        json!({
            "action_id":"inspect", "source":"slot", "slot":null,
            "origin":"remote", "payload":{"id":7}
        })
    );
    for (surface, opening) in [("a", true), ("b", true), ("a", false)] {
        let changes = host.subscribe();
        action("toggle", surface, Value::Null).await;
        let state = result(changes).await;
        assert_eq!(state["right_panel"]["open"], opening, "{state}");
        if opening {
            assert_eq!(state["right_panel"]["mode"], "docked");
        }
        let reply = call(&host, "bridge", "plugins.list", json!({})).await;
        let event = events(&reply, "plugins.surface_event").next().unwrap();
        assert_eq!(event["surface_id"], surface);
        assert_eq!(event["params"]["open"], opening);
    }
    let changes = host.subscribe();
    let bytes = 3 * 1024 * 1024;
    action(
        "image",
        "a",
        json!({"images":[{"media_type":"image/png","data_base64":"A".repeat(bytes)}]}),
    )
    .await;
    assert_eq!(result(changes).await, bytes);
    let err = call(
        &host,
        "bridge",
        "plugins.list",
        json!({"extra":"a".repeat(bytes)}),
    )
    .await;
    assert_eq!(err["error"]["code"], "payload_too_large");
    let changes = host.subscribe();
    action("invalid", "a", Value::Null).await;
    assert_eq!(result(changes).await["code"], "invalid_params");
    for field in [
        json!({"kind":"boolean","default":"true"}),
        json!({"kind":"number","default":"5"}),
        json!({"kind":"text","default":{}}),
        json!({"kind":"textarea","default":[]}),
        json!({"kind":"runner","default":false}),
        json!({"kind":"workspace","default":3}),
        json!({"kind":"bot","default":1}),
        json!({"kind":"select","options":[]}),
        json!({"kind":"select","options":[{"label":"空值","value":" "}]}),
        json!({"kind":"select","options":[{"label":"甲","value":"a"},{"label":"乙","value":"a"}]}),
        json!({"kind":"select","options":[{"label":"甲","value":"a"}],"default":"missing"}),
    ] {
        let mut field = field;
        field["key"] = json!("x");
        field["label"] = json!("字段");
        let changes = host.subscribe();
        action("invalid", "a", json!({"title":"测试","fields":[field]})).await;
        assert_eq!(result(changes).await["code"], "invalid_params");
    }
    let frames = call(&host, "bridge", "plugins.list", json!({})).await;
    assert_eq!(events(&frames, "plugins.surface_event").count(), 0);
    for view in [
        "plugin",
        "plugin:target",
        "target",
        "command",
        "settings",
        "plugins",
        "bot_web",
        "brain_web",
        "missing",
        "plugin:bridge",
        "plugin:disabled",
    ] {
        let changes = host.subscribe();
        action("navigate", "a", json!({"view":view})).await;
        let response = result(changes).await;
        let frames = call(&host, "bridge", "plugins.list", json!({})).await;
        let mut nav = events(&frames, "plugins.surface_event");
        if matches!(view, "missing" | "plugin:bridge" | "plugin:disabled") {
            assert_eq!(response["code"], "not_found");
            assert!(nav.next().is_none());
        } else {
            assert_eq!(response, json!({}));
            let view = if view == "brain_web" { "bot_web" } else { view };
            let plugin = matches!(view, "plugin" | "plugin:target" | "target");
            assert_eq!(
                nav.next().unwrap(),
                &json!({"plugin_id":"target","surface_id":"a","kind":"navigate",
                "params":{"view":if plugin{"plugin:target"}else{view},"plugin_id":plugin.then_some("target"),"session_id":null}})
            );
        }
    }
    host.set_slot_visible("target", PluginSlot::RightPanel, true)
        .unwrap();
    for mode in ["submit", "cancel", "release", "exit"] {
        let changes = host.subscribe();
        action("dialog", "a", Value::Null).await;
        let id = timeout(WAIT, async {
            loop {
                let reply = call(&host, "bridge", "plugins.list", json!({})).await;
                if let Some(dialog) =
                    events(&reply, "plugins.surface_event").find(|e| e["kind"] == "dialog")
                {
                    assert_eq!(dialog["surface_id"], "a");
                    assert_eq!(dialog["params"]["dialog"]["title"], "测试表单");
                    break dialog["params"]["request_id"].clone();
                };
            }
        })
        .await
        .unwrap();
        let wrong = call(
            &host,
            "bridge",
            "plugins.respond_dialog",
            json!({"surface_id":"b","request_id":id,"submitted":false}),
        )
        .await;
        assert_eq!(wrong["error"]["code"], "not_found");
        match mode {
            "release" => {
                call(
                    &host,
                    "bridge",
                    "plugins.release_surface",
                    json!({"surface_id":"a"}),
                )
                .await;
            }
            "exit" => host.stop_plugin("bridge").await.unwrap(),
            _ => {
                let mut params =
                    json!({"surface_id":"a","request_id":id,"submitted":mode=="submit"});
                if mode == "submit" {
                    params["values"] = json!({"name":"ok"});
                }
                let reply = call(&host, "bridge", "plugins.respond_dialog", params).await;
                assert_eq!(reply["result"], json!({"ok":true}));
            }
        }
        let expected = if mode == "submit" {
            json!({"submitted":true,"values":{"name":"ok"}})
        } else {
            json!({"submitted":false,"values":{}})
        };
        assert_eq!(result(changes).await, expected);
    }
    assert!(host.stop_all().await.is_empty());
}

#[test]
fn dialog_schema_requires_routing_and_typed_response_fields() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let mut event = json!({"event":"plugins.surface_event","params":{
        "plugin_id":"form","surface_id":"phone:2","kind":"dialog",
        "params":{"request_id":"request","dialog":{"title":"新建","fields":[{"key":"content","kind":"textarea","label":"内容","required":true}]}}
    }});
    validator.validate(&event).unwrap();
    let mut invalid = event.clone();
    invalid["params"]["params"]["dialog"]["fields"][0]["default"] = json!([]);
    assert!(!validator.is_valid(&invalid));
    invalid["params"]["params"]["dialog"]["fields"][0] =
        json!({"key":"x","kind":"select","label":"选项","options":[]});
    assert!(!validator.is_valid(&invalid));
    event["params"]["surface_id"] = Value::Null;
    assert!(!validator.is_valid(&event));
    event["params"]["kind"] = json!("navigate");
    event["params"]["params"] =
        json!({"view":"plugin:sample","plugin_id":"sample","session_id":null});
    assert!(!validator.is_valid(&event));
    event["params"]["surface_id"] = json!("phone:2");
    validator.validate(&event).unwrap();
    event["params"]["params"]["view"] = json!("command");
    assert!(!validator.is_valid(&event));
    let mut reply = json!({"id":"reply","method":"plugins.respond_dialog","params":{"request_id":"request","submitted":false}});
    validator.validate(&reply).unwrap();
    reply["params"]["values"] = json!(["invalid"]);
    assert!(!validator.is_valid(&reply));
}

#[tokio::test]
async fn unknown_action_origin_uses_the_remote_mount() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    probe(root, "bridge", BRIDGE);
    let path = write_plugin(
        root,
        "target",
        r#"
import json,sys
for line in sys.stdin:
    frame=json.loads(line)
    if frame.get('event')=='host.shutdown': break
    if frame.get('event')=='ui.slot_state' and frame['params']['visible']:
        print(json.dumps(dict(id=1,method='ui.set_modal',params=dict(open=True))),flush=True)
    if frame.get('id')==1:
        assert frame['result']=={},frame
        print(json.dumps(dict(event='app.log',params=dict(level='info',message='mounted'))),flush=True)
"#,
    );
    let manifest = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        manifest.replace("\"settings_section\"", "\"settings_section\",\"modal\""),
    )
    .unwrap();
    let host = discover(runtime(), root, [root]);
    host.start_enabled_plugins().await;
    let mut changes = host.subscribe();
    let mount = call(
        &host,
        "bridge",
        "plugins.set_slot_visible",
        json!({"plugin_id":"target","slot":"settings_section","visible":true,"surface_id":"phone"}),
    )
    .await;
    wait_change(&mut changes, "target", |c| *c == PluginChange::Logs).await;
    let after = call(&host, "bridge", "plugins.list", json!({})).await;
    let received = events(&mount, "plugins.surface_event")
        .chain(events(&after, "plugins.surface_event"))
        .collect::<Vec<_>>();
    assert_eq!(
        received,
        [&json!({"plugin_id":"target","surface_id":"phone","kind":"modal","params":{"open":true}})]
    );
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn desktop_header_opens_its_own_panel_while_phone_has_review_open() {
    struct Desktop(tokio::sync::mpsc::UnboundedSender<(String, Value)>);
    impl tether_plugins::HostBridge for Desktop {
        fn call_app(&self, _: &str, method: &str, params: Value) -> tether_plugins::BridgeFuture {
            self.0.send((method.to_owned(), params)).unwrap();
            let result = if method == "app.get_state" {
                json!({"right_panel":{"open":false,"plugin_id":null},"command_tabs":[]})
            } else {
                json!({})
            };
            Box::pin(async move { Ok(result) })
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = "review-fixture";
    let manifest = write_plugin(
        root,
        id,
        r#"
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
"#,
    );
    let source = fs::read_to_string(&manifest)
        .unwrap()
        .replace("settings_section", "right_panel");
    fs::write(manifest, source).unwrap();
    probe(root, "bridge", BRIDGE);
    let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
    let host = PluginHost::discover_in_with_settings_and_bridge(
        runtime(),
        [root],
        PluginSettingsStore::new(
            root.join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        Arc::new(Desktop(tx)),
    );
    host.start_enabled_plugins().await;
    let mount = call(
        &host,
        "bridge",
        "plugins.set_slot_visible",
        json!({"plugin_id":id,"slot":"right_panel","visible":true,"surface_id":"phone"}),
    )
    .await;
    assert_eq!(mount["result"]["merged_visible"], true);
    host.dispatch_action_from(id, "toggle_diff", Value::Null, "header_action", None)
        .await
        .unwrap();
    assert_eq!(
        timeout(WAIT, calls.recv()).await.unwrap().unwrap().0,
        "app.get_state"
    );
    assert_eq!(
        timeout(WAIT, calls.recv()).await.unwrap().unwrap(),
        ("ui.set_right_panel".into(), json!({"open":true}))
    );
    let reply = call(&host, "bridge", "plugins.list", json!({})).await;
    assert_eq!(events(&reply, "plugins.surface_event").count(), 0);
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn desktop_file_open_replaces_phone_action_origin_without_disconnect() {
    struct Desktop(tokio::sync::mpsc::UnboundedSender<String>);
    impl tether_plugins::HostBridge for Desktop {
        fn call_app(&self, _: &str, method: &str, _: Value) -> tether_plugins::BridgeFuture {
            self.0.send(method.to_owned()).unwrap();
            Box::pin(async { Ok(json!({})) })
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    probe(root, "bridge", BRIDGE);
    let path = write_plugin(
        root,
        "viewer",
        r#"
import json,sys
for line in sys.stdin:
    f=json.loads(line)
    if f.get("event")=="host.shutdown": break
    if f.get("event")=="ui.action":
        print(json.dumps(dict(id="phone",method="ui.set_right_panel",params=dict(open=True))),flush=True)
    elif f.get("id")=="phone":
        print(json.dumps(dict(event="app.log",params=dict(level="info",message="mounted"))),flush=True)
    elif f.get("method")=="ui.open_file":
        print(json.dumps(dict(id=f["id"],ok=True,result=dict(handled=True))),flush=True)
        for method in ["ui.set_right_panel","ui.set_command_tab"]:
            print(json.dumps(dict(id=method,method=method,params=dict(open=True))),flush=True)
"#,
    );
    let source = fs::read_to_string(&path).unwrap();
    fs::write(
        path,
        format!(
            r#"{}
slots=["right_panel","command_tab"]
[[file_handlers]]
id="viewer"
label="文件"
extensions=["*"]
"#,
            source.split("slots =").next().unwrap()
        ),
    )
    .unwrap();
    let (tx, mut desktop) = tokio::sync::mpsc::unbounded_channel();
    let host = PluginHost::discover_in_with_settings_and_bridge(
        runtime(),
        [root],
        PluginSettingsStore::new(
            root.join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        Arc::new(Desktop(tx)),
    );
    host.start_enabled_plugins().await;
    let mut changes = host.subscribe();
    let reply = call(
        &host,
        "bridge",
        "plugins.dispatch_action",
        json!({"plugin_id":"viewer","action_id":"show","surface_id":"phone"}),
    )
    .await;
    assert_eq!(reply["ok"], true);
    wait_change(&mut changes, "viewer", |c| *c == PluginChange::Logs).await;
    let after = call(&host, "bridge", "plugins.list", json!({})).await;
    assert!(events(&reply, "plugins.surface_event")
        .chain(events(&after, "plugins.surface_event"))
        .any(|event| event["surface_id"] == "phone" && event["kind"] == "right_panel"));
    assert!(desktop.try_recv().is_err());
    let file = root.join("readme.md");
    fs::write(&file, "桌面文件").unwrap();
    assert!(host.open_file(&file, None).await);
    let mut methods = Vec::new();
    for _ in 0..2 {
        methods.push(timeout(WAIT, desktop.recv()).await.unwrap().unwrap());
    }
    methods.sort();
    assert_eq!(methods, ["ui.set_command_tab", "ui.set_right_panel"]);
    let after = call(&host, "bridge", "plugins.list", json!({})).await;
    assert_eq!(events(&after, "plugins.surface_event").count(), 0);
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn managed_sessions_and_uninstall_are_visible_to_subscribed_surfaces() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    probe(root, "bridge", BRIDGE);
    let frontend = root.join("frontend");
    fs::create_dir_all(frontend.join("dist")).unwrap();
    fs::write(frontend.join("dist/index.HTmL"), "").unwrap();
    fs::write(
        frontend.join("plugin.toml"),
        super::webview::FRONTEND_MANIFEST.replace("[\"sessions\"]", "[\"sessions\",\"plugins\"]"),
    )
    .unwrap();
    write_plugin(root, "owner", PROBE);
    let runtime = Arc::new(
        TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap(),
    );
    let workspace = runtime
        .add_workspace(root, tether_core::AccessMode::ReadOnly)
        .unwrap();
    let host = PluginHost::discover_with_trusted_root(
        runtime.clone(),
        [root],
        PluginSettingsStore::new(
            root.join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        Arc::new(tether_plugins::NoopHostBridge),
        Some(root.into()),
    );
    host.start_plugin("bridge").await.unwrap();
    host.set_active_webview(Some("frontend")).unwrap();
    let mut web = host.subscribe_webview_events();
    let created = host
        .call_webview_rpc(
            "frontend",
            "core.create_session",
            json!({"workspace_id":workspace.id,"runner_id":"codex","title":"托管","managed":true}),
        )
        .await
        .unwrap();
    let session = runtime
        .get_session(created["id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        host.webview_init_payload("frontend").unwrap()["snapshot"]["sessions"][0]["owner_plugin"],
        "frontend"
    );
    host.push_runtime_event(RuntimeEvent::SessionUpserted(session));
    let update = web.try_recv().unwrap();
    assert_eq!(update.event, "core.session_updated");
    assert_eq!(update.params["session"]["owner_plugin"], "frontend");
    host.uninstall_plugin("owner").await.unwrap();
    let reply = call(&host, "bridge", "plugins.list", json!({})).await;
    assert!(!reply["result"]["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["id"] == "owner"));
    let removed = events(&reply, "plugins.changed")
        .find(|event| event["change"] == "removed")
        .unwrap();
    assert_eq!(removed["plugin_id"], "owner");
    let mut last = web.try_recv().unwrap();
    while let Ok(event) = web.try_recv() {
        last = event;
    }
    assert_eq!(last.event, "plugins.changed");
    assert_eq!(&last.params, removed);
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn remote_progressive_surface_maps_legacy_kinds_without_crossing_viewports() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    probe(root, "bridge", BRIDGE);
    probe(
        root,
        "target",
        r#"
slots=["popover","right_panel","command_tab"]
[[entries.header_actions]]
id="preview"
mode="popover"
label="预览"
icon="file"
scope="context"
views=["command"]
surfaces=["card","panel","tab"]
[[entries.header_actions]]
id="other"
mode="action"
icon="file"
label="其他"
surfaces=["tab"]
"#,
    );
    let host = discover(runtime(), root, [root]);
    host.start_enabled_plugins().await;
    let invoke = async |surface: &str, method: &str, params: Value| {
        let mut changes = host.subscribe();
        let reply = call(&host,"bridge","plugins.dispatch_action",json!({
            "plugin_id":"target","surface_id":surface,"action_id":method,"source":"probe","payload":params
        })).await;
        assert_eq!(reply["ok"], true, "{reply}");
        wait_change(&mut changes, "target", |c| *c == PluginChange::Logs).await;
        let response: Value =
            serde_json::from_slice(&fs::read(root.join("target/result.json")).unwrap()).unwrap();
        let rest = call(&host, "bridge", "plugins.list", json!({})).await;
        let events = events(&reply, "plugins.surface_event")
            .chain(events(&rest, "plugins.surface_event"))
            .map(|e| {
                assert_eq!(e["surface_id"], surface);
                (
                    e["kind"].as_str().unwrap().to_owned(),
                    e["params"]["open"] == true,
                )
            })
            .collect::<Vec<_>>();
        (response, events)
    };
    let (error, _) = invoke("a", "ui.set_surface", json!({"open":true})).await;
    assert_eq!(error["error"]["code"], "invalid_params");
    for (surface, method, params, expected) in [
        (
            "a",
            "ui.set_surface",
            json!({"open":true,"mode":"card"}),
            vec![("popover", true)],
        ),
        (
            "a",
            "ui.set_surface",
            json!({"open":true,"mode":"card"}),
            vec![],
        ),
        (
            "b",
            "ui.set_right_panel",
            json!({"open":true}),
            vec![("right_panel", true)],
        ),
        (
            "a",
            "ui.set_right_panel",
            json!({"open":true}),
            vec![("popover", false), ("right_panel", true)],
        ),
        (
            "a",
            "ui.set_surface",
            json!({"open":true,"mode":"tab","entry_id":"preview"}),
            vec![("right_panel", false), ("command_tab", true)],
        ),
        (
            "a",
            "ui.set_surface",
            json!({"open":false,"entry_id":"preview"}),
            vec![("command_tab", false)],
        ),
    ] {
        let (reply, events) = invoke(surface, method, params).await;
        assert_eq!(reply["ok"], true, "{reply}");
        let changes: Vec<_> = self::events(&reply, "ui.surface_changed")
            .map(|change| {
                assert_eq!(change["entry_id"], "preview");
                let mode: tether_plugins::SurfaceMode =
                    serde_json::from_value(change["mode"].clone()).unwrap();
                (mode.kind(), change["visible"] == true)
            })
            .collect();
        assert_eq!(changes, expected);
        assert_eq!(
            events,
            expected
                .into_iter()
                .map(|(k, b)| (k.to_owned(), b))
                .collect::<Vec<_>>()
        );
    }
    let (state, _) = invoke("b", "app.get_state", json!({})).await;
    assert_eq!(state["result"]["right_surface"]["mode"], "panel");
    assert_eq!(state["result"]["right_panel"]["mode"], "overlay");
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn message_block_context_is_atomic_for_renders_and_patches() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    probe(root, "bridge", BRIDGE);
    probe(root, "target", "slots=['settings_section']");
    let host = discover(runtime(), root, [root]);
    host.start_enabled_plugins().await;
    let render = |tree: Value| {
        call(
            &host,
            "target",
            "ui.render",
            json!({"slot":"settings_section","root":tree}),
        )
    };
    let patch = |node: Value| {
        call(
            &host,
            "target",
            "ui.render_patch",
            json!({"slot":"settings_section","key":"inner","node":node}),
        )
    };
    let legacy = json!({"kind":"chat_message","role":"assistant","content":"旧正文"});
    assert_eq!(render(legacy.clone()).await["ok"], true);
    let mut empty = json!({"kind":"chat_message","role":"assistant","blocks":[]});
    assert_eq!(render(empty.clone()).await["ok"], true);
    let fields = json!({
        "content":"","content_format":"plain","reply_to":{"label":"上文"},"process_groups":[],
        "changed_files":[],"images":[{"path":"x"}],"status_detail":"","status_tone":"info"
    });
    for (name, value) in fields.as_object().unwrap() {
        let mut bad = empty.clone();
        bad[name] = value.clone();
        assert_eq!(
            render(bad).await["error"]["code"],
            "invalid_params",
            "{name}"
        );
    }
    for (kind, field, max) in [
        ("diff", "old_text", 65536),
        ("diff", "new_text", 65536),
        ("diff", "patch", 65536),
        ("terminal", "output", 32768),
    ] {
        let mut block = if kind == "diff" {
            json!({"kind":kind,"path":"a"})
        } else {
            json!({"kind":kind})
        };
        block[field] = json!("é".repeat(max / 2));
        empty["blocks"] = json!([block]);
        assert_eq!(render(empty.clone()).await["ok"], true);
        empty["blocks"][0][field] = json!("é".repeat(max / 2 + 1));
        assert_eq!(
            render(empty.clone()).await["error"]["code"],
            "invalid_params"
        );
    }
    let tree = |child: Value| {
        json!({"kind":"chat_message","role":"assistant","blocks":[
        {"kind":"turn_stream","session_id":"s","request_id":"r"},
        {"kind":"custom","node":{"kind":"column","children":[{"kind":"row","children":[child]}]}}]})
    };
    let duplicate = json!({"kind":"chat_message","role":"assistant","blocks":[
        {"kind":"terminal","key":"same","output":"x"},{"kind":"terminal","key":"same","output":"y"}
    ]});
    assert_eq!(render(duplicate).await["error"]["code"], "invalid_params");
    let valid = tree(json!({"kind":"text","key":"inner","value":"旧"}));
    assert_eq!(render(valid).await["ok"], true);
    let before = host.snapshot("target").unwrap();
    for bad in [
        legacy,
        json!({"kind":"chat_timeline","items":[]}),
        json!({"kind":"chat_composer","value":"","input_key":"x","action_id":"send"}),
        json!({"kind":"scroll","children":[]}),
        json!({"kind":"textarea","value":"","action_id":"edit"}),
        json!({"kind":"diff_editor","path":"a","original":"","modified":""}),
    ] {
        let sub = json!({"kind":"column","key":"inner","children":[bad]});
        serde_json::from_value::<tether_plugins::UiNode>(sub.clone()).unwrap();
        assert_eq!(
            render(tree(sub.clone())).await["error"]["code"],
            "invalid_params"
        );
        assert_eq!(patch(sub).await["error"]["code"], "invalid_params");
        let after = host.snapshot("target").unwrap();
        assert_eq!(before.views, after.views);
        assert_eq!(before.render_generations, after.render_generations);
    }
    assert_eq!(
        patch(json!({"kind":"button","key":"inner","label":"新","action_id":"go"})).await["ok"],
        true
    );
    let reply = call(
        &host,
        "bridge",
        "plugins.get_views",
        json!({"plugin_id":"target"}),
    )
    .await;
    let patches = events(&reply, "plugins.view_patched").collect::<Vec<_>>();
    assert_eq!(patches.len(), 1);
    assert_eq!(patches[0]["node"]["action_id"], "go");
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn remote_modal_full_keeps_logical_tab_and_physical_visibility_per_viewport() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    probe(root, "bridge", BRIDGE);
    probe(
        root,
        "room",
        r#"
slots=["main_view","popover","right_panel","modal"]
[entries.rail]
target="main_view"
label="房间"
icon="users"
[[entries.header_actions]]
id="local"
mode="popover"
icon="users"
label="成员"
scope="view_local"
auto_dock=false
fullscreen_mode="modal_full"
surfaces=["card","panel","tab"]
"#,
    );
    let host = discover(runtime(), root, [root]);
    host.start_enabled_plugins().await;
    let list = call(&host, "bridge", "plugins.list", json!({})).await;
    let summary = list["result"]["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "room")
        .unwrap();
    let entry = &summary["entries"]["header_actions"][0];
    assert_eq!(entry["auto_dock"], false);
    assert_eq!(entry["fullscreen_mode"], "modal_full");
    let visible = async |surface: &str, slot: &str, visible: bool| {
        let reply = call(
            &host,
            "bridge",
            "plugins.set_slot_visible",
            json!({"plugin_id":"room","slot":slot,"visible":visible,"surface_id":surface}),
        )
        .await;
        assert_eq!(reply["result"]["visible"], visible, "{reply}");
        reply["result"]["merged_visible"].clone()
    };
    let invoke = async |surface: &str, method: &str, params: Value| {
        let mut changes = host.subscribe();
        let reply=call(&host,"bridge","plugins.dispatch_action",json!({
            "plugin_id":"room","surface_id":surface,"action_id":method,"source":"probe","payload":params
        })).await;
        assert_eq!(reply["ok"], true, "{reply}");
        wait_change(&mut changes, "room", |c| *c == PluginChange::Logs).await;
        let response: Value =
            serde_json::from_slice(&fs::read(root.join("room/result.json")).unwrap()).unwrap();
        let rest = call(&host, "bridge", "plugins.list", json!({})).await;
        let sent = events(&reply, "plugins.surface_event")
            .chain(events(&rest, "plugins.surface_event"))
            .map(|e| {
                assert_eq!(e["surface_id"], surface);
                json!([e["kind"], e["params"]])
            })
            .collect::<Vec<_>>();
        (response, Value::Array(sent))
    };
    let state = async |surface: &str| {
        let (response, sent) = invoke(surface, "app.get_state", json!({})).await;
        assert_eq!(sent, json!([]));
        assert_eq!(response["ok"], true, "{response}");
        response
    };
    let open = json!({"open":true,"mode":"tab"});
    assert_eq!(
        invoke("a", "ui.set_surface", open.clone()).await.0["error"]["code"],
        "unavailable"
    );
    for surface in ["a", "b"] {
        visible(surface, "main_view", true).await;
    }
    assert_eq!(
        invoke("a", "ui.set_command_tab", json!({"open":true}))
            .await
            .0["error"]["code"],
        "forbidden"
    );
    invoke("a", "ui.set_surface", json!({"open":true,"mode":"panel"})).await;
    visible("a", "right_panel", true).await;
    invoke("b", "ui.set_surface", json!({"open":true,"mode":"card"})).await;
    let (reply, sent) = invoke("a", "ui.set_surface", open.clone()).await;
    assert_eq!(
        sent,
        json!([["right_panel",{"open":false}],["modal",{"open":true,"size":"full"}]])
    );
    assert_eq!(
        events(&reply, "ui.surface_changed")
            .cloned()
            .collect::<Vec<_>>(),
        vec![
            json!({"entry_id":"local","mode":"panel","visible":false}),
            json!({"entry_id":"local","mode":"tab","visible":true}),
        ]
    );
    assert_eq!(visible("a", "modal", true).await, true);
    visible("a", "right_panel", false).await;
    let reply = state("a").await;
    assert!(events(&reply, "ui.slot_state").any(|e| e == &json!({"slot":"modal","visible":true})));
    assert_eq!(reply["result"]["modal"]["size"], "full");
    assert_eq!(reply["result"]["right_surface"]["mode"], "tab");
    assert_eq!(reply["result"]["command_tabs"], json!([]));
    assert_eq!(reply["result"]["right_panel"]["open"], false);
    assert_eq!(state("b").await["result"]["right_surface"]["mode"], "card");
    for request in [
        open.clone(),
        json!({"open":true}),
        json!({"open":false,"mode":"card"}),
    ] {
        assert_eq!(invoke("a", "ui.set_surface", request).await.1, json!([]));
    }
    assert_eq!(visible("a", "modal", false).await, false);
    let closed = state("a").await;
    assert!(closed["result"]["right_surface"].is_null() && closed["result"]["modal"].is_null());
    assert!(
        events(&closed, "ui.surface_changed").any(|e| e["mode"] == "tab" && e["visible"] == false)
    );
    invoke("a", "ui.set_modal", json!({"open":true,"size":"full"})).await;
    visible("a", "modal", true).await;
    assert!(state("a").await["result"]["right_surface"].is_null());
    invoke("a", "ui.set_modal", json!({"open":false})).await;
    visible("a", "modal", false).await;
    invoke("a", "ui.set_surface", open.clone()).await;
    for expected in [json!([["modal",{"open":false}]]), json!([])] {
        assert_eq!(
            invoke("a", "ui.set_surface", json!({"open":false})).await.1,
            expected
        );
    }
    invoke("a", "ui.set_surface", open).await;
    visible("a", "modal", true).await;
    call(
        &host,
        "bridge",
        "plugins.release_surface",
        json!({"surface_id":"a"}),
    )
    .await;
    let after = state("a").await;
    assert!(after["result"]["modal"].is_null() && after["result"]["right_surface"].is_null());
    assert!(events(&after, "ui.slot_state").any(|e| e == &json!({"slot":"modal","visible":false})));
    assert_eq!(state("b").await["result"]["right_surface"]["mode"], "card");
    assert!(host.stop_all().await.is_empty());
}
