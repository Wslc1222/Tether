use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tether_core::{RuntimeEvent, SessionEvent, SessionEventKind, SqliteStore, TetherRuntime};
use tether_plugins::{PluginChange, PluginHost, PluginHostEvent, PluginSlot, PluginState, UiNode};
use tokio::{sync::broadcast, time::timeout};

const HELLO: &str = "hello-status";
const WAIT: Duration = Duration::from_secs(5);

mod install;
mod remote;
mod webview;

fn appearance(hex: &str) -> tether_plugins::PluginAppearance {
    tether_plugins::PluginAppearance {
        reading_width: tether_plugins::ReadingWidth::Standard,
        theme_preference: tether_plugins::ThemePreference::System,
        theme: tether_plugins::PluginTheme::Light,
        accent_hex: hex.into(),
        motion_mode: tether_plugins::PluginMotionMode::Crisp,
        reduce_motion: true,
        tokens: [("--tether-accent".into(), hex.into())].into(),
    }
}

#[tokio::test]
async fn preference_and_update_events_reach_only_explicit_process_subscribers() {
    let root = tempfile::tempdir().unwrap();
    for (id, topic) in [
        ("wildcard", "*"),
        ("motion-aware", "motion"),
        ("appearance-aware", "appearance"),
        ("updates-aware", "updates"),
    ] {
        let path = write_plugin(
            root.path(),
            id,
            r#"
import json, sys
with open("received.ndjson", "w", encoding="utf-8") as output:
    for line in sys.stdin:
        output.write(line)
        output.flush()
        if json.loads(line).get("event") == "host.shutdown":
            break
"#,
        );
        let source = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{source}\nsubscribe = ['{topic}']\n")).unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = discover(runtime, root.path(), [root.path()]);
    host.start_enabled_plugins().await;
    for id in [
        "wildcard",
        "motion-aware",
        "appearance-aware",
        "updates-aware",
    ] {
        assert_eq!(host.snapshot(id).unwrap().state, PluginState::Running);
    }

    host.push_update_state(json!({"phase":"checking"}));
    host.push_appearance(appearance("#0D9488"));
    host.push_appearance(appearance("#0D9488"));
    host.push_appearance(appearance("#FFFFFF"));
    host.push_appearance(tether_plugins::PluginAppearance {
        reading_width: tether_plugins::ReadingWidth::Wide,
        ..appearance("#FFFFFF")
    });
    host.push_app_state(tether_plugins::PluginAppState {
        active_view: Some("settings".into()),
        ..Default::default()
    });
    for id in [
        "wildcard",
        "motion-aware",
        "appearance-aware",
        "updates-aware",
    ] {
        let path = root.path().join(id).join("received.ndjson");
        let frames = timeout(WAIT, async {
            loop {
                let content = fs::read_to_string(&path).unwrap_or_default();
                let frames: Vec<serde_json::Value> = content
                    .lines()
                    .filter_map(|line| serde_json::from_str(line).ok())
                    .collect();
                if frames.iter().any(|frame| frame["event"] == "app.changed") {
                    break frames;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let updates: Vec<_> = frames
            .iter()
            .filter(|frame| frame["event"] == "app.update_changed")
            .collect();
        assert_eq!(updates.len(), usize::from(id == "updates-aware"), "{id}");
        if let Some(update) = updates.first() {
            assert_eq!(update["params"]["phase"], "checking");
        }
        let motion: Vec<_> = frames
            .iter()
            .filter(|frame| frame["event"] == "app.motion_changed")
            .collect();
        assert_eq!(motion.len(), usize::from(id == "motion-aware"), "{id}");
        let changes: Vec<_> = frames
            .iter()
            .filter(|frame| frame["event"] == "app.appearance_changed")
            .map(|frame| {
                (
                    &frame["params"]["accent_hex"],
                    &frame["params"]["reading_width"],
                )
            })
            .collect();
        if id == "appearance-aware" {
            assert_eq!(changes.len(), 3);
            assert_eq!(changes[0].0, "#0D9488");
            assert_eq!(changes[1].0, "#FFFFFF");
            assert_eq!(changes[1].1, "standard");
            assert_eq!(changes[2].1, "wide");
        } else {
            assert!(changes.is_empty());
        }
        if let Some(event) = motion.first() {
            assert_eq!(
                event["params"],
                json!({"motion_mode":"crisp","reduce_motion":true})
            );
        }
        for frame in frames
            .iter()
            .filter(|frame| matches!(frame["event"].as_str(), Some("host.init" | "app.changed")))
        {
            assert!(frame["params"]["app"].get("motion_mode").is_none());
            assert!(frame["params"]["app"].get("reduce_motion").is_none());
        }
    }
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn file_handlers_receive_local_files_on_demand_and_can_decline() {
    let root = tempfile::tempdir().unwrap();
    let manifest = write_plugin(
        root.path(),
        "preview",
        r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if request.get("method") != "ui.open_file":
        continue
    params = request["params"]
    assert params["handler_id"] == "trace"
    assert params["path"].startswith("/")
    handled = params["path"].endswith("/accepted.Trace.JSON") and params["anchor"] == "L10C3"
    print(json.dumps({"id":request["id"],"ok":True,"result":{"handled":handled}}), flush=True)
"#,
    );
    let contents = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{contents}\nactivation = 'on_demand'\n[[file_handlers]]\nid = 'trace'\nlabel = '查看追踪'\nextensions = ['trace.json']\n"),
    )
    .unwrap();
    let accepted = root.path().join("accepted.Trace.JSON");
    let declined = root.path().join("declined.trace.json");
    let unmatched = root.path().join("declined.json");
    for path in [&accepted, &declined, &unmatched] {
        fs::write(path, "").unwrap();
    }
    let directory = root.path().join("directory.trace.json");
    fs::create_dir(&directory).unwrap();
    let host = discover(runtime(), root.path(), [root.path()]);
    assert!(host.discovery_issues().is_empty());
    host.start_enabled_plugins().await;
    assert!(!host.open_file(&unmatched, None).await);
    assert!(!host.open_file(&directory, None).await);
    assert!(host.snapshot("preview").unwrap().pid.is_none());
    assert!(host.open_file(&accepted, Some("L10C3")).await);
    assert!(!host.open_file(&declined, None).await);
    host.set_plugin_enabled("preview", false).unwrap();
    assert!(!host.open_file(&accepted, Some("L10C3")).await);
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn python_example_renders_updates_and_persists_disable_until_restart() {
    let directory = tempfile::tempdir().unwrap();
    let host = discover(runtime(), directory.path(), [example_root()]);
    assert!(host.discovery_issues().is_empty());
    assert!(host
        .list_plugins()
        .iter()
        .any(|plugin| plugin.manifest.id == HELLO && plugin.state == PluginState::Stopped));
    let mut changes = host.subscribe();
    host.start_plugin(HELLO).await.unwrap();
    assert_example_render(&host, &mut changes, 0).await;
    let original = host.snapshot(HELLO).unwrap().pid.unwrap();
    host.start_plugin(HELLO).await.unwrap();
    assert_eq!(host.snapshot(HELLO).unwrap().pid, Some(original));

    host.push_runtime_event(RuntimeEvent::SessionEventAppended(session_event()));
    assert_example_render(&host, &mut changes, 1).await;
    host.dispatch_action_from(
        HELLO,
        "refresh",
        json!(null),
        "slot",
        Some(PluginSlot::RightPanel),
    )
    .await
    .unwrap();
    assert_example_render(&host, &mut changes, 1).await;

    host.set_plugin_enabled(HELLO, false).unwrap();
    assert_eq!(host.snapshot(HELLO).unwrap().pid, Some(original));
    let next = discover(runtime(), directory.path(), [example_root()]);
    next.start_enabled_plugins().await;
    assert!(next.snapshot(HELLO).unwrap().pid.is_none());
    assert!(next.stop_all().await.is_empty());
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn malformed_output_and_crash_leave_the_other_plugin_running() {
    let root = tempfile::tempdir().unwrap();
    write_plugin(
        root.path(),
        "fault",
        r#"
import sys
print('{bad json', flush=True)
print('synthetic stderr', file=sys.stderr, flush=True)
sys.exit(1)
"#,
    );
    let host = discover(runtime(), root.path(), [example_root(), root.path().into()]);
    let mut changes = host.subscribe();
    host.start_plugin(HELLO).await.unwrap();
    assert_example_render(&host, &mut changes, 0).await;
    host.start_plugin("fault").await.unwrap();
    wait_change(&mut changes, "fault", |change| {
        matches!(change, PluginChange::State(PluginState::Crashed { .. }))
    })
    .await;

    let fault = host.snapshot("fault").unwrap();
    assert!(matches!(fault.state, PluginState::Crashed { message }
        if message.contains("exit status: 1") && message.contains("synthetic stderr")));
    assert!(fault
        .logs
        .iter()
        .any(|log| log.level == "error" && log.message.contains("JSON-RPC")));
    assert!(fault.pid.is_none());
    host.push_runtime_event(RuntimeEvent::SessionEventAppended(session_event()));
    assert_example_render(&host, &mut changes, 1).await;
    assert_eq!(host.snapshot(HELLO).unwrap().state, PluginState::Running);
    assert!(host.stop_all().await.is_empty());
}

fn discover(
    runtime: Arc<TetherRuntime>,
    data: &Path,
    roots: impl IntoIterator<Item = impl AsRef<Path>>,
) -> PluginHost {
    use tether_plugins::settings::{MemorySecretStore, PluginSettingsStore};
    PluginHost::discover_in_with_settings(
        runtime,
        roots,
        PluginSettingsStore::new(
            data.join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    )
}

fn example_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

fn runtime() -> Arc<TetherRuntime> {
    Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap())
}

fn session_event() -> SessionEvent {
    SessionEvent {
        id: "event".into(),
        session_id: "session".into(),
        request_id: None,
        timestamp_ms: 0,
        kind: SessionEventKind::AssistantDelta {
            text: "合成会话事件".into(),
        },
    }
}

fn write_plugin(root: &Path, id: &str, source: &str) -> PathBuf {
    let plugin = root.join(id);
    fs::create_dir(&plugin).unwrap();
    fs::write(plugin.join("main script.py"), source).unwrap();
    let manifest = plugin.join("plugin.toml");
    fs::write(
        &manifest,
        format!(
            r#"
protocol_version = 3
id = "{id}"
name = "{id}"
version = "0.1.0"
entry = 'python3 "main script.py"'
slots = ["settings_section"]
"#
        ),
    )
    .unwrap();
    manifest
}

async fn assert_example_render(
    host: &PluginHost,
    changes: &mut broadcast::Receiver<PluginHostEvent>,
    count: usize,
) {
    wait_change(changes, HELLO, |change| {
        *change == PluginChange::StatusItems
    })
    .await;
    let rendered = host.snapshot(HELLO).unwrap();
    assert!(
        matches!(&rendered.views[&PluginSlot::RightPanel], UiNode::Card { children, .. }
        if matches!(&children[..],
            [UiNode::Text { value, .. }, UiNode::Button { action_id, .. }]
            if value == &format!("已收到会话事件：{count} 条") && action_id.as_deref() == Some("refresh")))
    );
    assert_eq!(rendered.status_items.len(), 1);
    assert_eq!(
        rendered.status_items[0].label,
        format!("{count} 条会话事件")
    );
}

async fn wait_change(
    changes: &mut broadcast::Receiver<PluginHostEvent>,
    id: &str,
    matches: impl Fn(&PluginChange) -> bool,
) {
    timeout(WAIT, async {
        loop {
            let event = changes.recv().await.unwrap();
            if event.plugin_id == id && matches(&event.change) {
                break;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("等待插件 {id} 变更超时"));
}

#[derive(Default)]
struct TestBridge(std::sync::Mutex<Vec<(String, String)>>);

impl tether_plugins::HostBridge for TestBridge {
    fn call_app(
        &self,
        id: &str,
        method: &str,
        params: serde_json::Value,
    ) -> tether_plugins::BridgeFuture {
        let reply = json!(["app", id, method, params]);
        Box::pin(async move { Ok(reply) })
    }

    fn call_bots(
        &self,
        id: &str,
        method: &str,
        params: serde_json::Value,
    ) -> tether_plugins::BridgeFuture {
        let reply = json!(["bots", id, method, params]);
        Box::pin(async move { Ok(reply) })
    }

    fn register_plugin_bot(
        &self,
        id: &str,
        spec: tether_plugins::PluginBotSpec,
        _: Option<tether_plugins::PluginBotHook>,
        _: Option<tether_plugins::PluginBotHook>,
    ) -> Result<(), String> {
        self.0.lock().unwrap().push((id.into(), spec.id));
        Ok(())
    }
}

#[tokio::test]
async fn right_panel_control_requires_a_declared_slot() {
    use tether_plugins::settings::{MemorySecretStore, PluginSettingsStore};
    let root = tempfile::tempdir().unwrap();
    for (id, declared) in [("with-panel", true), ("without-panel", false)] {
        let manifest = write_plugin(
            root.path(),
            id,
            r#"
import json, sys

def emit(**frame):
    print(json.dumps(frame), flush=True)

for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("event") == "host.init":
        plugin_id = frame["params"]["plugin_id"]
        params = dict(open=True, mode="docked")
        emit(id=1, method="ui.set_right_panel", params=params)
    elif frame.get("id") == 1:
        if plugin_id == "with-panel":
            assert frame["ok"] and frame["result"] == ["app", plugin_id, "ui.set_right_panel", params], frame
        else:
            assert not frame["ok"] and frame["error"]["code"] == "unavailable", frame
        emit(id=2, method="ui.set_command_tab", params=dict(open=True))
    elif frame.get("id") == 2:
        if plugin_id == "with-panel":
            assert frame["ok"] and frame["result"][2] == "ui.set_command_tab", frame
        else:
            assert not frame["ok"] and frame["error"]["code"] == "forbidden", frame
        emit(event="app.log", params=dict(level="info", message="right-panel checked"))
    elif frame.get("event") == "host.shutdown":
        break
"#,
        );
        if declared {
            let source = fs::read_to_string(&manifest).unwrap();
            fs::write(
                &manifest,
                source.replace("\"settings_section\"", "\"right_panel\", \"command_tab\""),
            )
            .unwrap();
        }
    }
    let host = PluginHost::discover_in_with_settings_and_bridge(
        runtime(),
        [root.path()],
        PluginSettingsStore::new(
            root.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        Arc::new(TestBridge::default()),
    );
    let mut changes = host.subscribe();
    for id in ["with-panel", "without-panel"] {
        host.start_plugin(id).await.unwrap();
        wait_change(&mut changes, id, |change| *change == PluginChange::Logs).await;
        assert!(host
            .snapshot(id)
            .unwrap()
            .logs
            .iter()
            .any(|log| log.message == "right-panel checked"));
    }
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn on_demand_plugin_tracks_subscriptions_visibility_and_host_services() {
    use tether_plugins::settings::{MemorySecretStore, PluginSettingsStore};
    let temp = tempfile::tempdir().unwrap();
    let manifest = write_plugin(
        temp.path(),
        "panel",
        r#"
import json, sys
def emit(**frame):
    print(json.dumps(frame),flush=True)

def call(method, **params):
    emit(id=method,method=method,params=params)
    reply=json.loads(sys.stdin.readline())
    assert reply["id"] == method and reply["ok"], reply
    return reply.get("result")

seen=[]
workspace_groups=None
for line in sys.stdin:
    f=json.loads(line)
    name=f.get("method") or f["event"]
    p=f["params"]
    if name=="host.shutdown":
        break
    if name=="host.init":
        workspace_groups=p["snapshot"]["workspace_groups"]
        assert len(workspace_groups)==1 and workspace_groups[0]["name"]=="分组", p
        assert p["snapshot"]["workspaces"][0]["group_id"]==workspace_groups[0]["id"], p
    elif name=="ui.action":
        if p["action_id"]=="open":
            for value in ["first","second"]:
                assert call("app.secrets_set",key="token",value=value)["ok"]
                assert call("app.secrets_get",key="token")=={"value":value}
                assert call("app.secrets_list")=={"keys":["token"]}
            assert call("app.secrets_delete",key="token")["ok"]
            assert call("app.secrets_get",key="token")=={"value":None}
            assert call("app.secrets_list")=={"keys":[]}
            for method in ["bots.list","app.toast"]:
                assert call(method,message="测试")==[method.split(".")[0],"panel",method,{"message":"测试"}]
            item=dict(id="tag",label="标记")
            call("ui.set_session_tags",tags=[dict(session_id="s",item=item)])
            call("ui.set_turn_annotations",session_id="s",request_id="r",items=[item])
            call("ui.set_badge",target="rail",count=3)
            call("ui.render",slot="settings_section",root=dict(kind="text",key="title",value="旧"))
            call("ui.render_patch",slot="settings_section",key="title",node=dict(kind="text",key="title",value="新"))
            topics=["sessions"]
        elif p["action_id"]=="subscribe_controls":
            topics=["sessions","controls"]
        elif p["action_id"]=="subscribe_usage":
            topics=["usage"]
        else:
            topics=["*"]
        assert call("events.subscribe",topics=topics)["topics"]==sorted(topics)
        emit(event="app.log",params=dict(level="info",message="订阅完成"))
    elif name=="ui.render_block":
        emit(id=f["id"],ok=True,result=dict(label=p["language"],node=dict(kind="log_list",entries=seen)))
        seen=[]
    elif name=="ui.slot_state":
        seen.append(name+":"+p["slot"]+":"+str(p["visible"]))
    elif name.startswith("core."):
        if name=="core.workspace_changed":
            assert p["workspace_groups"]==workspace_groups, p
            assert p["workspaces"][0]["group_id"]==workspace_groups[0]["id"], p
        elif name=="core.permission_mode_updated":
            assert p=={"mode":"full_access"}, p
        elif name=="core.title_generation_config_updated":
            assert p==dict(enabled=True,runner_id="test",model=None,thinking_level=None,service_tier=None), p
        seen.append(name)
"#,
    );
    fs::write(&manifest,fs::read_to_string(&manifest).unwrap()+"\nactivation='on_demand'\nrich_blocks=['trace']\n[[bots]]\nid='web'\ndisplay_name='网页'\n").unwrap();
    let bridge = Arc::new(TestBridge::default());
    let runtime = Arc::new(
        TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap(),
    );
    let workspace = runtime
        .add_workspace(temp.path(), tether_core::AccessMode::ReadOnly)
        .unwrap();
    let group = runtime.create_workspace_group("分组").unwrap();
    runtime
        .move_workspace(&workspace.id, Some(&group.id), None)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "codex",
            tether_core::SessionOrigin::Local,
            "会话",
            None,
            None,
        )
        .unwrap();
    let host = PluginHost::discover_in_with_settings_and_bridge(
        runtime,
        [temp.path()],
        PluginSettingsStore::new(
            temp.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        bridge.clone(),
    );
    host.start_enabled_plugins().await;
    assert_eq!(*bridge.0.lock().unwrap(), [("panel".into(), "web".into())]);
    assert!(host.snapshot("panel").unwrap().pid.is_none());
    let mut changes = host.subscribe();
    for (action, wildcard, controls, sessions) in [
        ("open", false, false, true),
        ("subscribe_controls", false, true, true),
        ("subscribe_usage", false, false, false),
        ("subscribe_all", true, true, true),
    ] {
        host.dispatch_action_from("panel", action, json!(null), "slot", None)
            .await
            .unwrap();
        wait_change(&mut changes, "panel", |change| {
            *change == PluginChange::Logs
        })
        .await;
        let snap = host.snapshot("panel").unwrap();
        assert_eq!(snap.session_tags["s"].label, "标记");
        assert_eq!(
            snap.turn_annotations[&("s".into(), "r".into())][0].id,
            "tag"
        );
        assert_eq!(snap.rail_badge.unwrap().count, 3);
        assert!(
            matches!(&snap.views[&PluginSlot::SettingsSection],UiNode::Text{value,..} if value=="新")
        );
        let sid = session.id.clone();
        for event in [
            RuntimeEvent::SessionUpserted(session.clone()),
            RuntimeEvent::SessionUnreadUpdated {
                session_id: sid.clone(),
                unread: session.unread,
            },
            RuntimeEvent::SessionEventAppended(session_event()),
            RuntimeEvent::SessionActivity {
                session_id: sid.clone(),
                request_id: "r".into(),
            },
            RuntimeEvent::UsageUpdated {
                session_id: sid.clone(),
                usage: Default::default(),
            },
            RuntimeEvent::RunnerListUpdated(vec![]),
            RuntimeEvent::AccountUpdated(Default::default()),
            RuntimeEvent::WorkspaceChanged,
            RuntimeEvent::QueueUpdated {
                session_id: sid.clone(),
                queued: vec![],
            },
            RuntimeEvent::QueueStartFailed {
                session_id: sid.clone(),
                message: "失败".into(),
            },
            RuntimeEvent::QuestionUpdated {
                session_id: sid.clone(),
                question: None,
            },
            RuntimeEvent::ApprovalUpdated {
                session_id: sid.clone(),
                approval: None,
            },
            RuntimeEvent::PermissionModeUpdated {
                mode: tether_core::PermissionMode::FullAccess,
            },
            RuntimeEvent::TitleGenerationConfigUpdated {
                config: tether_core::TitleGenerationConfig {
                    enabled: true,
                    runner_id: Some("test".into()),
                    ..Default::default()
                },
            },
            RuntimeEvent::RequestPersistenceFailed {
                session_id: sid.clone(),
                request_id: "r".into(),
                message: "失败".into(),
            },
            RuntimeEvent::SessionDeleted(sid),
        ] {
            host.push_runtime_event(event);
        }
        for visible in [true, true, false] {
            host.set_slot_visible("panel", PluginSlot::SettingsSection, visible)
                .unwrap();
        }
        let block = host.render_rich_block("panel", "trace", "").await.unwrap();
        assert_eq!(block.label.as_deref(), Some("trace"));
        let UiNode::LogList { entries, .. } = block.node else {
            panic!("缺少事件记录")
        };
        let mut expected = Vec::new();
        if sessions {
            expected.push("core.session_updated");
        }
        if !sessions {
            expected.push("core.usage_updated");
        }
        if wildcard {
            expected.extend([
                "core.session_event",
                "core.session_activity",
                "core.usage_updated",
            ]);
        }
        if sessions {
            expected.push("core.session_updated");
        }
        if wildcard {
            expected.extend([
                "core.runners_updated",
                "core.account_updated",
                "core.workspace_changed",
                "core.queue_updated",
                "core.queue_start_failed",
            ]);
        }
        if controls {
            expected.extend([
                "core.question_updated",
                "core.approval_updated",
                "core.permission_mode_updated",
                "core.title_generation_config_updated",
            ]);
        }
        if sessions {
            expected.extend(["core.request_persistence_failed", "core.session_deleted"]);
        }
        expected.extend([
            "ui.slot_state:settings_section:True",
            "ui.slot_state:settings_section:False",
        ]);
        assert_eq!(entries, expected);
    }
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn mcp_tools_and_resources_serve_both_targets_and_cancel_the_matching_call() {
    use tether_core::bot_tools::{ToolContent, ToolTarget};
    let temp = tempfile::tempdir().unwrap();
    write_plugin(
        temp.path(),
        "catalog",
        r#"
import json, sys
def emit(**frame):
    print(json.dumps(frame),flush=True)
def log(text):
    emit(event="app.log",params=dict(level="info",message=text))
pending={}
for line in sys.stdin:
    f=json.loads(line)
    if "ok" in f:
        assert f["ok"] and f["result"]["count"]==1,f
        log(f["id"])
        continue
    name=f.get("method") or f["event"]
    p=f["params"]
    if name=="host.shutdown":
        break
    if name=="host.init":
        emit(id="tools",method="mcp.register_tools",params=dict(tools=[
            dict(name="echo",description="回显",input_schema={"type":"object"},
                 annotations=dict(read_only_hint=True,open_world_hint=False))]))
        emit(id="resources",method="mcp.register_resources",params=dict(resources=[
            dict(uri="demo://status",name="状态")]))
    elif name=="mcp.call_tool":
        assert p["tool_name"]=="echo"
        assert p["caller_target"]==p["caller"]+"s"
        if p["arguments"].get("hold"):
            pending[p["call_id"]]=p["caller"]
            log("等待 "+p["caller"])
        else:
            emit(id=f["id"],ok=True,result=dict(content=[dict(type="text",text=p["caller"])]))
    elif name=="mcp.cancel_tool":
        log("已取消 "+pending.pop(p["call_id"]))
    elif name=="mcp.read_resource":
        assert p["caller_target"]==p["caller"]+"s"
        emit(id=f["id"],ok=True,result=dict(contents=[dict(uri=p["uri"],text=p["caller"])]))
"#,
    );
    let rt = runtime();
    let host = discover(rt.clone(), temp.path(), [temp.path()]);
    let mut changes = host.subscribe();
    host.start_plugin("catalog").await.unwrap();
    async fn wait_log(
        host: &PluginHost,
        changes: &mut broadcast::Receiver<PluginHostEvent>,
        text: &str,
    ) {
        timeout(WAIT, async {
            while !host
                .snapshot("catalog")
                .unwrap()
                .logs
                .iter()
                .any(|log| log.message == text)
            {
                changes.recv().await.unwrap();
            }
        })
        .await
        .unwrap();
    }
    wait_log(&host, &mut changes, "tools").await;
    wait_log(&host, &mut changes, "resources").await;
    for (target, caller) in [(ToolTarget::Bots, "bot"), (ToolTarget::Runners, "runner")] {
        let tool = rt.bot_tools.get_for(target, "catalog.echo").unwrap();
        assert_eq!(
            json!(tool.annotations),
            json!({"read_only_hint":true,"open_world_hint":false})
        );
        let reply = (tool.call)(caller.into(), Default::default())
            .await
            .unwrap();
        assert_eq!(
            reply.content,
            [ToolContent::Text {
                text: caller.into()
            }]
        );
        let resource = rt
            .bot_tools
            .get_resource_for(target, "demo://status")
            .unwrap();
        let contents = (resource.read)(caller.into(), resource.uri.clone())
            .await
            .unwrap();
        assert_eq!(contents[0].uri, resource.uri);
        assert_eq!(contents[0].text.as_deref(), Some(caller));
        let held = tokio::spawn((tool.call)(
            caller.into(),
            [("hold".into(), json!(true))].into_iter().collect(),
        ));
        wait_log(&host, &mut changes, &format!("等待 {caller}")).await;
        held.abort();
        assert!(held.await.unwrap_err().is_cancelled());
        wait_log(&host, &mut changes, &format!("已取消 {caller}")).await;
    }
    assert!(host.stop_all().await.is_empty());
    for target in [ToolTarget::Bots, ToolTarget::Runners] {
        assert!(rt.bot_tools.list_for(target).is_empty());
        assert!(rt.bot_tools.list_resources_for(target).is_empty());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn blocked_stdin_times_out_and_cleans_the_process_group() {
    let root = tempfile::tempdir().unwrap();
    write_plugin(
        root.path(),
        "blocked",
        r#"
import json
import subprocess
import sys
import time
child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(90)'])
print(json.dumps({'event':'ui.render','params':{'slot':'settings_section','root':{'kind':'text','value':str(child.pid)}}}), flush=True)
time.sleep(90)
"#,
    );
    let host = discover(runtime(), root.path(), [root.path()]);
    let mut changes = host.subscribe();
    host.start_plugin("blocked").await.unwrap();
    wait_render(&mut changes, "blocked").await;
    let running = host.snapshot("blocked").unwrap();
    let UiNode::Text { value, .. } = &running.views[&PluginSlot::SettingsSection] else {
        panic!("测试插件未报告后代进程 ID");
    };
    let descendant = value.parse().unwrap();
    host.dispatch_action_from(
        "blocked",
        "fill_pipe",
        json!("a".repeat(2 * 1024 * 1024)),
        "slot",
        None,
    )
    .await
    .unwrap();
    wait_change(&mut changes, "blocked", |change| matches!(change, PluginChange::State(PluginState::Crashed { message }) if message.contains("stdin"))).await;
    assert_gone(running.pid.unwrap()).await;
    assert_gone(descendant).await;
    assert!(host.stop_all().await.is_empty());
}

#[cfg(unix)]
async fn assert_gone(pid: u32) {
    timeout(WAIT, async {
        while unsafe { libc::kill(pid as libc::pid_t, 0) } == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("插件进程 {pid} 仍然存活"));
}

async fn wait_render(changes: &mut broadcast::Receiver<PluginHostEvent>, id: &str) {
    wait_change(changes, id, |change| {
        *change == PluginChange::Render(PluginSlot::SettingsSection)
    })
    .await;
}

#[tokio::test]
async fn managed_settings_deliver_secrets_and_persist_only_public_values() {
    use tether_plugins::settings::{MemorySecretStore, PluginSecretStore, PluginSettingsStore};
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let script = r#"
import json
import sys
for line in sys.stdin:
    msg = json.loads(line)
    if msg["event"] in ("host.init", "settings.updated"):
        settings = msg["params"]["settings"]
        value = settings["title"] + (":yes" if "token" in settings else ":no")
        print(json.dumps({"event":"ui.render","params":{"slot":"settings_section","root":{"kind":"text","value":value}}}), flush=True)
    if msg["event"] == "host.shutdown":
        break
"#;
    let manifest = write_plugin(root, "configured", script);
    fs::write(
        &manifest,
        fs::read_to_string(&manifest).unwrap()
            + r#"
[[settings]]
key = "title"
label = "标题"
kind = "text"
default = "默认"
[[settings]]
key = "token"
label = "密钥"
kind = "text"
secret = true
"#,
    )
    .unwrap();

    let path = root.join("plugin-settings.json");
    let secrets = Arc::new(MemorySecretStore::default());
    let host = PluginHost::discover_in_with_settings(
        runtime(),
        [root],
        PluginSettingsStore::new(&path, secrets.clone()),
    );
    let mut changes = host.subscribe();
    host.start_plugin("configured").await.unwrap();
    wait_render(&mut changes, "configured").await;
    host.save_plugin_settings(
        "configured",
        [
            ("title".into(), json!("已保存")),
            ("token".into(), json!("synthetic-secret")),
        ]
        .into(),
    )
    .unwrap();
    wait_render(&mut changes, "configured").await;
    let snapshot = host.snapshot("configured").unwrap();
    assert!(
        matches!(&snapshot.views[&PluginSlot::SettingsSection], UiNode::Text { value, .. } if value == "已保存:yes")
    );
    assert_eq!(snapshot.settings_values["token"], true);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap(),
        json!({"configured":{"title":"已保存"}})
    );
    assert_eq!(
        secrets.get("plugin:configured:token").unwrap().as_deref(),
        Some("synthetic-secret")
    );

    assert!(host.stop_all().await.is_empty());
    host.start_plugin("configured").await.unwrap();
    wait_render(&mut changes, "configured").await;
    assert!(
        matches!(&host.snapshot("configured").unwrap().views[&PluginSlot::SettingsSection], UiNode::Text { value, .. } if value == "已保存:yes")
    );
    host.clear_plugin_setting("configured", "token").unwrap();
    wait_render(&mut changes, "configured").await;
    assert_eq!(
        host.snapshot("configured").unwrap().settings_values["token"],
        false
    );
    assert!(secrets.get("plugin:configured:token").unwrap().is_none());
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn wildcard_handles_dotfiles_after_all_exact_handlers() {
    let root = tempfile::tempdir().unwrap();
    for (id, extension) in [("a-any", "*"), ("z-exact", "png")] {
        let manifest = write_plugin(
            root.path(),
            id,
            r#"
import json, sys
for line in sys.stdin:
    frame=json.loads(line)
    if frame.get("method")=="ui.open_file":
        p=frame["params"]
        accepted=p["handler_id"]==("z-exact" if p["path"].endswith(".PNG") else "a-any")
        print(json.dumps(dict(id=frame["id"],ok=True,result=dict(handled=accepted))),flush=True)
"#,
        );
        let original = fs::read_to_string(&manifest).unwrap();
        fs::write(manifest,format!("{original}\n[[file_handlers]]\nid='{id}'\nlabel='预览'\nextensions=['{extension}']\n")).unwrap();
    }
    let host = discover(runtime(), root.path(), [root.path()]);
    for name in ["image.PNG", "Dockerfile", "Makefile", ".env", ".gitignore"] {
        let path = root.path().join(name);
        fs::write(&path, "test").unwrap();
        assert!(host.open_file(&path, None).await, "{name}");
    }
    host.stop_all().await;
}

#[tokio::test]
async fn process_focus_events_exclude_wildcard_and_clear_on_restart() {
    use tether_plugins::PluginAppState;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for (id, topic) in [("caller", "focus"), ("observer", "*")] {
        let path = write_plugin(
            root,
            id,
            r#"
import sys,json
def send(**frame): print(json.dumps(frame),flush=True)
for line in sys.stdin:
    f=json.loads(line)
    if f.get("event")=="host.shutdown":break
    if f.get("event")=="app.focus_changed":
        with open("changes","a") as out: out.write(json.dumps(f["params"])+"\n")
    if f.get("event")=="ui.action":
        send(id=1,method="app.set_view_context",params={"runner_ids":["first"]})
    if f.get("id")==1:
        assert f["ok"]
        send(event="app.log",params={"level":"info","message":"done"})
"#,
        );
        let source = fs::read_to_string(&path)
            .unwrap()
            .replace("settings_section", "main_view");
        fs::write(path,format!("{source}\nsubscribe=['{topic}']\n[entries.rail]\nicon='file'\nlabel='主区'\ntarget='main_view'")).unwrap();
    }
    let host = discover(runtime(), root, [root]);
    host.push_app_state(PluginAppState {
        active_view: Some("plugin:caller".into()),
        ..Default::default()
    });
    host.start_enabled_plugins().await;
    let mut changes = host.subscribe();
    for _ in 0..2 {
        host.dispatch_action_from("caller", "focus", json!({}), "slot", None)
            .await
            .unwrap();
        wait_change(&mut changes, "caller", |change| {
            *change == PluginChange::Logs
        })
        .await;
    }
    host.stop_plugin("caller").await.unwrap();
    host.start_plugin("caller").await.unwrap();
    assert!(host.snapshot("caller").unwrap().view_context.is_none());
    assert!(host.stop_all().await.is_empty());
    assert!(!root.join("observer/changes").exists());
    let changes = fs::read_to_string(root.join("caller/changes")).unwrap();
    let frames: Vec<serde_json::Value> = changes
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        frames
            .iter()
            .filter(|v| v["runner_ids"] == json!(["first"]))
            .count(),
        1
    );
}

#[test]
fn session_notifications_require_a_startup_process() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-manifest-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = write_plugin(dir.path(), "routing", "");
    fs::write(path.with_file_name("index.html"), "").unwrap();
    for (entry, mode, valid) in [
        (true, "startup", true),
        (true, "on_demand", false),
        (false, "startup", false),
    ] {
        let mut manifest = json!({
            "protocol_version":3,"id":"routing","name":"提醒","version":"1","activation":mode,
            "slots":["main_view"],"webview":{"entry":"index.html"},
            "entries":{"session_notifications":true,"rail":{"icon":"list","label":"提醒","target":"main_view"}}
        });
        if entry {
            manifest["entry"] = json!("python3 main.py");
        }
        assert_eq!(validator.is_valid(&manifest), valid);
        fs::write(&path, toml::to_string(&manifest).unwrap()).unwrap();
        let host = discover(runtime(), dir.path(), [dir.path()]);
        assert_eq!(host.snapshot("routing").is_some(), valid);
    }
}

#[tokio::test]
async fn session_notification_routes_are_ordered_atomic_and_process_scoped() {
    for allowed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = write_plugin(
            dir.path(),
            "routing",
            r#"
import json, sys, os
def send(i, params):
    print(json.dumps(dict(id=i,method='ui.set_session_notifications',params=params)),flush=True)
def expect(i, error=None):
    response=json.loads(sys.stdin.readline())
    assert response['id']==i, response
    if error:
        assert response['error']['code']==error, response
    else:
        assert response['result']=={'ok':True}, response
assert json.loads(sys.stdin.readline())['event']=='host.init'
events=['completed','failed','question','approval']
item=dict(session_id=' s ',request_id=' turn ',action_id=' open ',subtitle=' 群 ',payload=[1],
          suppress_events=['question'],suppress_when_view_active=True)
if os.path.exists('allowed'):
    for i in range(40):
        send(i,dict(items=[dict(item,session_id=str(i))]))
    send(40,dict(items=[]))
    send(41,dict(items=[item,dict(session_id='silent',suppress_events=events)]))
    for i in range(42):
        expect(i)
    for params in [[[]], dict(items=[['s','open',None]]), dict(items={}),
                   dict(items=[item,dict(item,session_id='s')]),dict(items=[],extra=True),
                   dict(items=[dict(session_id='s')]),
                   dict(items=[dict(session_id='s',suppress_events=events[:3])]),
                   dict(items=[dict(item,suppress_events=['failed','failed'])]),
                   dict(items=[dict(item,suppress_events=['unknown'])]),
                   dict(items=[dict(item,suppress_when_view_active=1)]),
                   *[dict(items=[dict(item,**{k:v})]) for k in ('action_id','session_id','request_id','subtitle','extra') for v in (' ',None)]]:
        send(42,params)
        expect(42,'invalid_params')
else:
    send(0,dict(items=[item]))
    expect(0,'forbidden')
print(json.dumps(dict(event='app.log',params=dict(level='info',message='checked'))),flush=True)
for line in sys.stdin:
    if json.loads(line)['event']=='ui.action': sys.exit(1)
"#,
        );
        if allowed {
            fs::write(path.with_file_name("allowed"), "").unwrap();
            fs::write(
                &path,
                format!(
                    "{}\n[entries]\nsession_notifications=true",
                    fs::read_to_string(&path).unwrap()
                ),
            )
            .unwrap();
        }
        let host = discover(runtime(), dir.path(), [dir.path()]);
        let mut changes = host.subscribe();
        host.start_enabled_plugins().await;
        wait_change(&mut changes, "routing", |change| {
            *change == PluginChange::Logs
                && host
                    .snapshot("routing")
                    .unwrap()
                    .logs
                    .iter()
                    .any(|log| log.message == "checked")
        })
        .await;
        let routes = host.snapshot("routing").unwrap().session_notifications;
        assert_eq!(routes.len(), if allowed { 2 } else { 0 });
        if allowed {
            assert_eq!(routes["silent"].action_id, None);
            assert_eq!(routes["silent"].request_id, None);
            assert!(!routes["silent"].suppress_when_view_active);
            assert_eq!(routes["s"].request_id.as_deref(), Some("turn"));
            assert!(routes["s"].suppress_when_view_active);
            assert_eq!(routes["s"].action_id.as_deref(), Some("open"));
            assert_eq!(routes["s"].subtitle.as_deref(), Some("群"));
            assert_eq!(routes["s"].payload, Some(json!([1])));
            for enabled in [false, true] {
                host.set_plugin_enabled("routing", enabled).unwrap();
                assert_eq!(
                    host.snapshot("routing").unwrap().session_notifications,
                    routes
                );
            }
            host.dispatch_action_from("routing", "exit", json!(null), "notification", None)
                .await
                .unwrap();
            wait_change(&mut changes, "routing", |change| {
                matches!(change, PluginChange::State(PluginState::Crashed { .. }))
            })
            .await;
            assert!(host
                .snapshot("routing")
                .unwrap()
                .session_notifications
                .is_empty());
        }
        host.stop_all().await;
    }
}

#[tokio::test]
async fn gemini_web_declarative_plugin_registers_without_process() {
    let manifest_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../plugins/gemini-web/plugin.toml");
    let raw = fs::read_to_string(&manifest_path).unwrap();
    let table: toml::Value = toml::from_str(&raw).unwrap();
    let json_manifest = serde_json::to_value(&table).unwrap();

    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-manifest-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    assert!(
        validator.is_valid(&json_manifest),
        "plugins/gemini-web/plugin.toml 不符合 schema: {:?}",
        validator.iter_errors(&json_manifest).collect::<Vec<_>>()
    );

    let parsed: tether_plugins::PluginManifest = toml::from_str(&raw).unwrap();
    assert!(parsed.entry.is_none());
    assert!(parsed.webview.is_none());
    assert!(parsed.slots.is_empty());
    assert_eq!(parsed.bots.len(), 1);

    use tether_plugins::settings::{MemorySecretStore, PluginSettingsStore};

    type CapturedBot = (String, tether_plugins::PluginBotSpec, bool, bool);
    struct CapturingBridge(Arc<std::sync::Mutex<Vec<CapturedBot>>>);
    impl tether_plugins::HostBridge for CapturingBridge {
        fn call_app(
            &self,
            _: &str,
            _: &str,
            _: serde_json::Value,
        ) -> tether_plugins::BridgeFuture {
            Box::pin(async { Ok(json!({})) })
        }

        fn call_bots(
            &self,
            _: &str,
            _: &str,
            _: serde_json::Value,
        ) -> tether_plugins::BridgeFuture {
            Box::pin(async { Ok(json!({})) })
        }

        fn register_plugin_bot(
            &self,
            plugin_id: &str,
            spec: tether_plugins::PluginBotSpec,
            on_connect: Option<tether_plugins::PluginBotHook>,
            on_disconnect: Option<tether_plugins::PluginBotHook>,
        ) -> Result<(), String> {
            self.0.lock().unwrap().push((
                plugin_id.into(),
                spec,
                on_connect.is_some(),
                on_disconnect.is_some(),
            ));
            Ok(())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("gemini-web");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(plugin_dir.join("plugin.toml"), &raw).unwrap();

    let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
    let host = PluginHost::discover_in_with_settings_and_bridge(
        runtime(),
        [dir.path()],
        PluginSettingsStore::new(
            dir.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        Arc::new(CapturingBridge(captured.clone())),
    );
    assert!(
        host.discovery_issues().is_empty(),
        "{:?}",
        host.discovery_issues()
    );
    host.set_plugin_enabled("gemini-web", true).unwrap();
    host.start_enabled_plugins().await;

    let snapshot = host.snapshot("gemini-web").unwrap();
    assert_eq!(snapshot.state, PluginState::Stopped);

    let registered = captured.lock().unwrap();
    assert_eq!(registered.len(), 1);
    let (owner, spec, has_connect, has_disconnect) = &registered[0];
    assert_eq!(owner, "gemini-web");
    assert!(!has_connect);
    assert!(!has_disconnect);
    assert_eq!(spec.id, "gemini-web");
    assert_eq!(spec.display_name, "Gemini 网页");
    assert_eq!(spec.web_url.as_deref(), Some("https://gemini.google.com/app"));
    assert!(!spec.managed);

    assert_eq!(spec.fields.len(), 1);
    assert_eq!(spec.fields[0].id, "web_url");
    assert_eq!(spec.fields[0].kind, "web_url");
    assert_eq!(
        spec.fields[0].default.as_deref(),
        Some("https://gemini.google.com/app")
    );

    let presentation = spec.web_presentation.as_ref().unwrap();
    assert_eq!(presentation.route_prefix.as_deref(), Some("/"));
    assert_eq!(presentation.target, "bard-sidenav");
    assert_eq!(presentation.content, "bard-sidenav-content");
    assert_eq!(
        presentation.required,
        vec![
            "bard-sidenav-container",
            "bard-sidenav",
            "bard-sidenav-content",
        ]
    );
    assert_eq!(presentation.excluded_routes.len(), 12);
    assert!(presentation.excluded_routes.iter().any(|r| r == "/login"));
    assert!(presentation
        .excluded_routes
        .iter()
        .any(|r| r == "/notebooks"));

    let notification = spec.web_notification.as_ref().unwrap();
    assert!(notification
        .busy_selectors
        .iter()
        .any(|s| s == "model-response [aria-busy='true']"));
    assert!(notification
        .busy_selectors
        .iter()
        .any(|s| s == "button[aria-label*='Stop' i]"));
    assert_eq!(notification.latest_message_selectors.len(), 4);
    assert_eq!(notification.incoming_message_selectors.len(), 2);
    assert_eq!(notification.outgoing_message_selectors.len(), 3);
    assert_eq!(notification.message_container_selectors.len(), 5);
}

#[tokio::test]
async fn plugin_host_registers_emits_validates_and_clears_mcp_events() {
    use tether_core::bot_tools::ToolTarget;

    let temp = tempfile::tempdir().unwrap();
    write_plugin(
        temp.path(),
        "evt-demo",
        r#"
import json, sys
def emit(**frame):
    print(json.dumps(frame), flush=True)
def log(text):
    emit(event="app.log", params=dict(level="info", message=text))
for line in sys.stdin:
    f = json.loads(line)
    if "ok" in f:
        log(json.dumps({"id": f["id"], "ok": f["ok"], "result": f.get("result")}))
        if f["id"] == "reg":
            emit(id="bad_id", method="mcp.emit_event", params=dict(name="task_done", event_id="bad id", data={"tag": "ok"}))
            emit(id="bad_data", method="mcp.emit_event", params=dict(name="task_done", data={}))
            emit(id="good", method="mcp.emit_event", params=dict(name="task_done", event_id="evt_custom:1", timestamp_ms=1234, data={"tag": "ok"}))
        continue
    name = f.get("method") or f["event"]
    if name == "host.shutdown":
        break
    if name == "host.init":
        emit(id="reg", method="mcp.register_events", params=dict(events=[
            dict(
                name="task_done",
                description="任务完成",
                input_schema={"type": "object", "properties": {"group_id": {"type": "string"}}},
                payload_schema={"type": "object", "required": ["tag"]},
                targets=["bots"],
            )
        ]))
"#,
    );
    let rt = runtime();
    let mut events_rx = rt.bot_tools.subscribe_events();
    let host = discover(rt.clone(), temp.path(), [temp.path()]);
    let mut changes = host.subscribe();
    host.start_plugin("evt-demo").await.unwrap();

    async fn wait_reply(
        host: &PluginHost,
        changes: &mut broadcast::Receiver<PluginHostEvent>,
        id: &str,
    ) -> serde_json::Value {
        timeout(WAIT, async {
            loop {
                if let Some(found) = host
                    .snapshot("evt-demo")
                    .unwrap()
                    .logs
                    .iter()
                    .find_map(|log| {
                        let value: serde_json::Value = serde_json::from_str(&log.message).ok()?;
                        (value["id"] == id).then_some(value)
                    })
                {
                    break found;
                }
                changes.recv().await.unwrap();
            }
        })
        .await
        .unwrap()
    }

    let reg = wait_reply(&host, &mut changes, "reg").await;
    assert_eq!(reg["ok"], json!(true));
    assert_eq!(reg["result"], json!({"count": 1}));

    let bad_id = wait_reply(&host, &mut changes, "bad_id").await;
    assert_eq!(bad_id["ok"], json!(false));

    let bad_data = wait_reply(&host, &mut changes, "bad_data").await;
    assert_eq!(bad_data["ok"], json!(false));

    let good = wait_reply(&host, &mut changes, "good").await;
    assert_eq!(good["ok"], json!(true));
    assert_eq!(good["result"], json!({"event_id": "evt_custom:1"}));

    let published = timeout(WAIT, events_rx.recv()).await.unwrap().unwrap();
    assert_eq!(published.name, "evt-demo.task_done");
    assert_eq!(published.event_id, "evt_custom:1");
    assert_eq!(published.timestamp_ms, 1234);
    assert_eq!(published.data["tag"], json!("ok"));
    assert_eq!(published.targets, vec![ToolTarget::Bots]);

    assert!(rt
        .bot_tools
        .get_event_for(ToolTarget::Bots, "evt-demo.task_done")
        .is_some());
    assert!(rt.bot_tools.list_events_for(ToolTarget::Runners).is_empty());

    host.stop_plugin("evt-demo").await.unwrap();
    assert!(rt.bot_tools.list_events_for(ToolTarget::Bots).is_empty());
}

#[tokio::test]
async fn patches_share_untouched_slots_and_reject_invalid_trees_before_copying() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = write_plugin(
        dir.path(),
        "patch-test",
        r#"
import json, sys
def emit(**frame):
    print(json.dumps(frame),flush=True)
def call(method, **params):
    emit(id=method,method=method,params=params)
    return json.loads(sys.stdin.readline())
def message(extra):
    item=dict(kind="tool_call",tool_name="read",summary="",content=[dict(type="text",text='"'*60000)])
    size=len(json.dumps(item,separators=(',',':')).encode())
    item["summary"]="a"*(131072-size+extra)
    return dict(kind="chat_message",key="tool",role="assistant",process_groups=[dict(id="g",items=[item])])
for line in sys.stdin:
    frame=json.loads(line)
    if frame.get("event")=="host.init":
        title=dict(kind="text",key="title",value="旧")
        custom=dict(kind="chat_message",role="assistant",blocks=[dict(kind="custom",node=dict(kind="text",key="inner",value="内"))])
        assert call("ui.render",slot="settings_section",root=title)["ok"]
        assert call("ui.render",slot="right_panel",root=dict(kind="column",children=[title,message(0),custom]))["ok"]
    elif frame.get("event")=="ui.action":
        action=frame["params"]["action_id"]
        if action=="reject":
            for node in [message(1),dict(kind="column",key="title",children=[dict(kind="text",key="inner",value="重复")]),dict(kind="markdown",key="inner",content="非法")]:
                response=call("ui.render_patch",slot="right_panel",key=node["key"],node=node)
                assert response["error"]["code"]=="invalid_params",response
        else:
            assert call("ui.render_patch",slot="right_panel",key="title",node=dict(kind="text",key="title",value="新"))["ok"]
        emit(event="app.log",params=dict(level="info",message=action))
    elif frame.get("event")=="host.shutdown":
        break
"#,
    );
    let source = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        source.replace(
            "[\"settings_section\"]",
            "[\"settings_section\",\"right_panel\"]",
        ),
    )
    .unwrap();
    let host = discover(runtime(), dir.path(), [dir.path()]);
    let mut events = host.subscribe();
    host.start_enabled_plugins().await;
    let panel = PluginSlot::RightPanel;
    let settings = PluginSlot::SettingsSection;
    wait_change(&mut events, "patch-test", |c| {
        *c == PluginChange::Render(panel)
    })
    .await;
    let original = host.snapshot("patch-test").unwrap();
    for action in ["reject", "accept"] {
        host.dispatch_action_from("patch-test", action, json!(null), "slot", None)
            .await
            .unwrap();
        wait_change(&mut events, "patch-test", |c| *c == PluginChange::Logs).await;
        let current = host.snapshot("patch-test").unwrap();
        assert_eq!(current.logs.back().unwrap().message, action);
        assert!(std::ptr::eq(
            &original.views[&settings],
            &current.views[&settings]
        ));
        if action == "reject" {
            assert!(std::ptr::eq(
                &original.views[&panel],
                &current.views[&panel]
            ));
            assert_eq!(original.render_generations, current.render_generations);
        } else {
            assert_eq!(
                current.render_generations[&panel],
                original.render_generations[&panel] + 1
            );
            assert_eq!(
                serde_json::to_value(&original.views[&panel]).unwrap()["children"][0]["value"],
                "旧"
            );
            assert_eq!(
                serde_json::to_value(&current.views[&panel]).unwrap()["children"][0]["value"],
                "新"
            );
        }
    }
    host.stop_plugin("patch-test").await.unwrap();
}
