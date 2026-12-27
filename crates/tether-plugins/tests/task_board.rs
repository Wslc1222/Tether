use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tether_core::{
    bot_tools::ToolTarget, AccessMode, RuntimeEvent, SessionOrigin, SessionStatus, SqliteStore,
    TetherRuntime,
};
use tether_plugins::{
    settings::{MemorySecretStore, PluginSettingsStore},
    BridgeFuture, HostBridge, PluginAppState, PluginChange, PluginHost, PluginHostEvent,
    PluginSlot, PluginState, RpcFrame,
};
use tokio::{sync::broadcast, time::timeout};

const TASK_BOARD: &str = "task-board";
const WAIT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct RecordingBridge {
    calls: Mutex<Vec<(String, String, Value)>>,
    dialog_reply: Mutex<Option<Value>>,
}

impl RecordingBridge {
    fn take_calls(&self) -> Vec<(String, String, Value)> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }

    fn set_dialog_reply(&self, reply: Value) {
        *self.dialog_reply.lock().unwrap() = Some(reply);
    }
}

impl HostBridge for RecordingBridge {
    fn call_app(&self, plugin_id: &str, method: &str, params: Value) -> BridgeFuture {
        self.calls
            .lock()
            .unwrap()
            .push((plugin_id.to_owned(), method.to_owned(), params));
        let reply = if method == "ui.show_dialog" {
            self.dialog_reply
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| json!({"submitted": false, "values": {}}))
        } else {
            json!({})
        };
        Box::pin(async move { Ok(reply) })
    }
}

fn plugins_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

fn objects(value: &Value) -> Box<dyn Iterator<Item = &Value> + '_> {
    match value {
        Value::Object(fields) => {
            Box::new(std::iter::once(value).chain(fields.values().flat_map(objects)))
        }
        Value::Array(items) => Box::new(items.iter().flat_map(objects)),
        _ => Box::new(std::iter::empty()),
    }
}

async fn wait_for_change(
    changes: &mut broadcast::Receiver<PluginHostEvent>,
    predicate: impl Fn(&PluginChange) -> bool,
) {
    timeout(WAIT, async {
        loop {
            let event = changes.recv().await.unwrap();
            if event.plugin_id == TASK_BOARD && predicate(&event.change) {
                break;
            }
        }
    })
    .await
    .expect("等待 task-board 插件事件超时");
}

async fn wait_for_tool(runtime: &TetherRuntime, target: ToolTarget, name: &str) {
    timeout(WAIT, async {
        while runtime.bot_tools.get_for(target, name).is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("等待注册 MCP 工具 {name} 超时"));
}

#[tokio::test]
async fn task_board_mcp_crud_live_session_jump_and_persistence() {
    let temp = tempfile::tempdir().unwrap();
    let workspace_dir = temp.path().join("demo-repo");
    fs::create_dir(&workspace_dir).unwrap();

    let runtime = Arc::new(
        TetherRuntime::with_default_runners(SqliteStore::open_in_memory().unwrap()).unwrap(),
    );
    let workspace = runtime
        .add_workspace(&workspace_dir, AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "codex",
            SessionOrigin::Bot {
                bot_id: "dot".into(),
            },
            "修复登录状态机",
            None,
            None,
        )
        .unwrap();

    let settings_path = temp.path().join("plugin-settings.json");
    let data_dir = temp.path().join("plugin-data");
    let bridge = Arc::new(RecordingBridge::default());

    let host = PluginHost::discover_in_with_settings_and_bridge(
        runtime.clone(),
        [plugins_root()],
        PluginSettingsStore::new(&settings_path, Arc::new(MemorySecretStore::default())),
        bridge.clone(),
    );
    assert!(
        host.discovery_issues().is_empty(),
        "{:?}",
        host.discovery_issues()
    );

    let mut changes = host.subscribe();
    host.start_plugin(TASK_BOARD).await.unwrap();
    wait_for_change(&mut changes, |c| {
        *c == PluginChange::Render(PluginSlot::LeftSidebar)
    })
    .await;

    // 1. 验证 Bot 与执行器双目标均已注册全部 MCP 工具与资源
    for target in [ToolTarget::Bots, ToolTarget::Runners] {
        for (name, read_only, destructive) in [
            ("list_tasks", true, false),
            ("get_task", true, false),
            ("create_task", false, false),
            ("update_task", false, false),
            ("delete_task", false, true),
            ("clear_completed", false, true),
        ] {
            let tool_name = format!("task-board.{name}");
            wait_for_tool(&runtime, target, &tool_name).await;
            let tool = runtime.bot_tools.get_for(target, &tool_name).unwrap();
            assert_eq!(
                json!(tool.annotations),
                json!({
                    "read_only_hint":read_only, "destructive_hint":destructive,
                    "idempotent_hint":read_only, "open_world_hint":false
                }),
                "{target:?} {name}"
            );
        }
        assert!(runtime
            .bot_tools
            .get_resource_for(target, "task-board://board")
            .is_some());
    }

    // 2. Bot 通过 MCP 创建任务：只能新增为 todo，拒绝 status/priority/tags/title，允许 assignee/session_id
    let create = runtime
        .bot_tools
        .get_for(ToolTarget::Bots, "task-board.create_task")
        .unwrap();
    for rejected in [
        json!({ "content": "不允许状态", "status": "done" }),
        json!({ "content": "不允许优先级", "priority": "high" }),
        json!({ "content": "不允许标签", "tags": ["auth"] }),
        json!({ "title": "旧版标题字段" }),
    ] {
        assert!(
            (create.call)(
                "dot".into(),
                serde_json::from_value(rejected.clone()).unwrap()
            )
            .await
            .is_err(),
            "create_task 应拒绝 {rejected}"
        );
    }

    let created = (create.call)(
        "dot".into(),
        serde_json::from_value(json!({
            "content": "重构 OAuth 回调超时重试与状态清理",
            "session_id": session.id,
            "assignee": "dot"
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let created_data = created.structured.unwrap();
    let task_id = created_data["task"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created_data["task"]["status"], "todo");
    assert!(created_data["task"].get("priority").is_none());
    assert!(created_data["task"].get("tags").is_none());
    assert!(created_data["task"].get("title").is_none());
    assert_eq!(created_data["task"]["workspace_id"], workspace.id);
    assert_eq!(created_data["task"]["assignee"], "dot");
    assert_eq!(created_data["task"]["session"]["exists"], true);
    assert_eq!(created_data["task"]["session"]["title"], "修复登录状态机");
    assert_eq!(created_data["counts"]["todo"], 1);

    // 同一任务的新建、状态流转和关联会话变化共用一条未读。
    let update = runtime
        .bot_tools
        .get_for(ToolTarget::Bots, "task-board.update_task")
        .unwrap();
    wait_for_change(&mut changes, |c| {
        *c == PluginChange::Render(PluginSlot::LeftSidebar)
    })
    .await;
    assert_eq!(
        host.snapshot(TASK_BOARD).unwrap().rail_badge.unwrap().count,
        1
    );
    for status in ["in_progress", "needs_input", "in_progress"] {
        (update.call)(
            "dot".into(),
            serde_json::from_value(json!({ "task_id": task_id, "status": status })).unwrap(),
        )
        .await
        .unwrap();
        wait_for_change(&mut changes, |c| {
            *c == PluginChange::Render(PluginSlot::LeftSidebar)
        })
        .await;
        assert_eq!(
            host.snapshot(TASK_BOARD).unwrap().rail_badge.unwrap().count,
            1
        );
    }
    // 3. 验证实时会话状态更新只展示徽标、不擅自修改任务所在列
    for status in [
        SessionStatus::Running,
        SessionStatus::Completed,
        SessionStatus::Running,
        SessionStatus::Completed,
    ] {
        let mut updated_session = session.clone();
        updated_session.status = status;
        host.push_runtime_event(RuntimeEvent::SessionUpserted(updated_session));
        wait_for_change(&mut changes, |c| {
            *c == PluginChange::Render(PluginSlot::LeftSidebar)
        })
        .await;
        assert_eq!(
            host.snapshot(TASK_BOARD).unwrap().rail_badge.unwrap().count,
            1
        );
    }

    assert!(!host
        .snapshot(TASK_BOARD)
        .unwrap()
        .views
        .contains_key(&PluginSlot::MainView));
    host.set_slot_visible(TASK_BOARD, PluginSlot::MainView, true)
        .unwrap();
    wait_for_change(&mut changes, |c| *c == PluginChange::Badge).await;
    assert!(host.snapshot(TASK_BOARD).unwrap().rail_badge.is_none());

    wait_for_change(&mut changes, |c| {
        *c == PluginChange::Render(PluginSlot::MainView)
    })
    .await;
    let snap = host.snapshot(TASK_BOARD).unwrap();
    let main_json = serde_json::to_value(&snap.views[&PluginSlot::MainView]).unwrap();
    assert!(main_json
        .to_string()
        .contains("重构 OAuth 回调超时重试与状态清理"));
    assert!(main_json.to_string().contains("修复登录状态机"));

    let get = runtime
        .bot_tools
        .get_for(ToolTarget::Bots, "task-board.get_task")
        .unwrap();
    let fetched = (get.call)(
        "dot".into(),
        serde_json::from_value(json!({ "task_id": task_id })).unwrap(),
    )
    .await
    .unwrap();
    let fetched_data = fetched.structured.unwrap();
    assert_eq!(fetched_data["task"]["status"], "in_progress");
    assert_eq!(fetched_data["task"]["session"]["status"], "completed");

    // 4. Bot 更新任务为已完成（done）
    let updated = (update.call)(
        "dot".into(),
        serde_json::from_value(json!({
            "task_id": task_id,
            "status": "done"
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let updated_data = updated.structured.unwrap();
    assert_eq!(updated_data["task"]["status"], "done");
    assert_eq!(updated_data["counts"]["done"], 1);
    assert_eq!(updated_data["counts"]["active"], 0);
    wait_for_change(&mut changes, |c| {
        *c == PluginChange::Render(PluginSlot::MainView)
    })
    .await;
    let board =
        serde_json::to_value(&host.snapshot(TASK_BOARD).unwrap().views[&PluginSlot::MainView])
            .unwrap();
    let card_badge = objects(&board)
        .find(|node| node["action_id"] == "open_session")
        .expect("看板上的关联会话徽章");
    assert_eq!(card_badge["kind"], "button");
    assert_eq!(card_badge["payload"]["session_id"], session.id);
    let workspace_metadata = objects(&board)
        .find(|node| node["kind"] == "box" && node["tooltip"] == "demo-repo")
        .expect("看板上的工作区说明");
    assert!(objects(workspace_metadata).any(|node| {
        node["kind"] == "text"
            && node["value"]
                .as_str()
                .is_some_and(|value| value.contains("demo-repo"))
    }));

    // 5. 点击已完成任务后显示选中条，只有会话徽章触发跳转。
    host.dispatch_action_from(
        TASK_BOARD,
        "set_view",
        json!({ "value": "list" }),
        "slot",
        Some(PluginSlot::MainView),
    )
    .await
    .unwrap();
    wait_for_change(&mut changes, |c| {
        *c == PluginChange::Render(PluginSlot::MainView)
    })
    .await;

    bridge.take_calls();
    host.dispatch_action_from(
        TASK_BOARD,
        "select_task",
        json!({ "task_id": task_id }),
        "slot",
        Some(PluginSlot::MainView),
    )
    .await
    .unwrap();
    wait_for_change(&mut changes, |c| {
        *c == PluginChange::Render(PluginSlot::MainView)
    })
    .await;
    assert!(bridge.take_calls().is_empty());
    let snapshot = host.snapshot(TASK_BOARD).unwrap();
    assert!(!snapshot.manifest.entries.rail.unwrap().context_actions);
    let context = snapshot.view_context.unwrap();
    assert_eq!(context.workspace_id.as_ref(), Some(&workspace.id));
    assert_eq!(context.session_id.as_ref(), Some(&session.id));
    assert!(context.runner_ids.is_empty());
    let list_json = serde_json::to_value(&snapshot.views[&PluginSlot::MainView]).unwrap();
    let selected = objects(&list_json)
        .find(|node| node["key"] == format!("selected-detail-{task_id}"))
        .unwrap();
    let session_badge = objects(selected)
        .find(|node| node["action_id"] == "open_session")
        .unwrap();
    assert_eq!(session_badge["kind"], "button");
    assert_eq!(session_badge["icon"], "external-link");
    assert!(session_badge["tooltip"]
        .as_str()
        .unwrap()
        .starts_with("打开关联会话 · "));
    let status = objects(selected)
        .find(|node| node["action_id"] == "change_selected_status")
        .unwrap();
    assert_eq!(status["kind"], "select");
    assert_eq!(status["selected"], "done");
    assert!(objects(&list_json).any(|node| node["kind"] == "scroll" && node["grow"] == true));
    assert!(objects(&list_json).all(|node| node["tone"] != "bot" && node["label"] != "dot"));
    assert!(objects(&list_json)
        .filter_map(|node| node["subtitle"].as_str())
        .all(|subtitle| !subtitle.contains("dot")));
    for (action, icon, label) in [
        ("edit_task", "pencil", "编辑"),
        ("delete_task", "trash-2", "删除"),
    ] {
        let button = objects(selected)
            .find(|node| node["action_id"] == action)
            .unwrap();
        assert_eq!(button["kind"], "button");
        assert_eq!(button["icon"], icon);
        assert_eq!(button["label"], label);
        assert_eq!(button["icon_only"], true);
        assert_eq!(button["tone"], "ghost");
        assert_eq!(button["size"], "xs");
    }

    host.dispatch_action_from(
        TASK_BOARD,
        "open_session",
        session_badge["payload"].clone(),
        "slot",
        Some(PluginSlot::MainView),
    )
    .await
    .unwrap();
    timeout(WAIT, async {
        loop {
            let calls = bridge.take_calls();
            if let Some((_, _, params)) = calls
                .into_iter()
                .find(|(_, method, _)| method == "app.navigate")
            {
                assert_eq!(
                    params,
                    json!({ "view": "command", "session_id": session.id })
                );
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("点击会话徽章未触发 app.navigate");

    host.dispatch_action_from(
        TASK_BOARD,
        "change_selected_status",
        json!({ "value": "needs_input" }),
        "slot",
        Some(PluginSlot::MainView),
    )
    .await
    .unwrap();
    wait_for_change(&mut changes, |c| {
        *c == PluginChange::Render(PluginSlot::MainView)
    })
    .await;
    let after_select = (get.call)(
        "dot".into(),
        serde_json::from_value(json!({ "task_id": task_id })).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        after_select.structured.unwrap()["task"]["status"],
        "needs_input"
    );

    // 6. 验证新建弹窗只包含 content + workspace_id（不暴露负责方/关联会话/标签/状态）
    bridge.take_calls();
    bridge.set_dialog_reply(json!({ "submitted": false, "values": {} }));
    host.dispatch_action_from(
        TASK_BOARD,
        "new_task",
        json!(null),
        "slot",
        Some(PluginSlot::MainView),
    )
    .await
    .unwrap();
    timeout(WAIT, async {
        loop {
            let calls = bridge.take_calls();
            if let Some((_, _, params)) = calls
                .into_iter()
                .find(|(_, method, _)| method == "ui.show_dialog")
            {
                let keys: Vec<&str> = params["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| f["key"].as_str().unwrap())
                    .collect();
                assert_eq!(keys, ["content", "workspace_id"]);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("新建待办未触发 ui.show_dialog");

    // 7. 通过 ui.show_dialog 编辑任务（仅改 content/status/workspace_id，保留 MCP 填入的 assignee/session_id）
    bridge.set_dialog_reply(json!({
        "submitted": true,
        "values": {
            "content": "重构 OAuth 回调（已复核）",
            "status": "done",
            "workspace_id": workspace.id
        }
    }));
    host.dispatch_action_from(
        TASK_BOARD,
        "edit_task",
        json!({ "task_id": task_id }),
        "slot",
        Some(PluginSlot::MainView),
    )
    .await
    .unwrap();
    wait_for_change(&mut changes, |c| {
        *c == PluginChange::Render(PluginSlot::MainView)
    })
    .await;
    let after_edit = (get.call)(
        "dot".into(),
        serde_json::from_value(json!({ "task_id": task_id })).unwrap(),
    )
    .await
    .unwrap()
    .structured
    .unwrap();
    assert_eq!(after_edit["task"]["content"], "重构 OAuth 回调（已复核）");
    assert_eq!(after_edit["task"]["assignee"], "dot");
    assert_eq!(after_edit["task"]["session_id"], session.id);

    // 8. 读取 MCP 资源与持久化文件，确认不存储会话聊天正文
    let resource = runtime
        .bot_tools
        .get_resource_for(ToolTarget::Bots, "task-board://board")
        .unwrap();
    let contents = (resource.read)("dot".into(), resource.uri.clone())
        .await
        .unwrap();
    let board_json: Value = serde_json::from_str(contents[0].text.as_deref().unwrap()).unwrap();
    assert_eq!(board_json["counts"]["done"], 1);

    let store_path = data_dir.join(TASK_BOARD).join("tasks.json");
    let persisted: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
    assert_eq!(persisted["unread_count"], 0);
    assert_eq!(persisted["unread_task_ids"], json!([]));
    assert_eq!(persisted["tasks"].as_array().unwrap().len(), 1);
    assert!(persisted["tasks"][0].get("events").is_none());
    assert!(persisted["tasks"][0].get("messages").is_none());

    // 9. 停止并重启插件，验证持久化加载、delete_task 与 clear_completed
    assert!(host.stop_all().await.is_empty());

    let host2 = PluginHost::discover_in_with_settings_and_bridge(
        runtime.clone(),
        [plugins_root()],
        PluginSettingsStore::new(&settings_path, Arc::new(MemorySecretStore::default())),
        bridge.clone(),
    );
    let mut changes2 = host2.subscribe();
    host2.start_plugin(TASK_BOARD).await.unwrap();
    wait_for_change(&mut changes2, |c| {
        *c == PluginChange::Render(PluginSlot::LeftSidebar)
    })
    .await;
    assert_eq!(
        host2.snapshot(TASK_BOARD).unwrap().state,
        PluginState::Running
    );
    wait_for_tool(&runtime, ToolTarget::Bots, "task-board.list_tasks").await;

    let list = runtime
        .bot_tools
        .get_for(ToolTarget::Bots, "task-board.list_tasks")
        .unwrap();
    let listed = (list.call)("dot".into(), Default::default()).await.unwrap();
    assert_eq!(listed.structured.unwrap()["counts"]["done"], 1);

    let clear = runtime
        .bot_tools
        .get_for(ToolTarget::Bots, "task-board.clear_completed")
        .unwrap();
    let cleared = (clear.call)("dot".into(), Default::default())
        .await
        .unwrap();
    assert_eq!(cleared.structured.unwrap()["removed_count"], 1);
    wait_for_change(&mut changes2, |c| {
        *c == PluginChange::Render(PluginSlot::LeftSidebar)
    })
    .await;
    assert!(host2.snapshot(TASK_BOARD).unwrap().rail_badge.is_none());

    let create2 = runtime
        .bot_tools
        .get_for(ToolTarget::Runners, "task-board.create_task")
        .unwrap();
    let temp_task = (create2.call)(
        "codex".into(),
        serde_json::from_value(json!({ "content": "临时清理任务" })).unwrap(),
    )
    .await
    .unwrap();
    let temp_id = temp_task.structured.unwrap()["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_for_change(&mut changes2, |c| {
        *c == PluginChange::Render(PluginSlot::LeftSidebar)
    })
    .await;
    assert_eq!(
        host2
            .snapshot(TASK_BOARD)
            .unwrap()
            .rail_badge
            .unwrap()
            .count,
        1
    );

    let delete = runtime
        .bot_tools
        .get_for(ToolTarget::Bots, "task-board.delete_task")
        .unwrap();
    let deleted = (delete.call)(
        "dot".into(),
        serde_json::from_value(json!({ "task_id": temp_id })).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(deleted.structured.unwrap()["deleted"], true);
    wait_for_change(&mut changes2, |c| {
        *c == PluginChange::Render(PluginSlot::LeftSidebar)
    })
    .await;
    assert!(host2.snapshot(TASK_BOARD).unwrap().rail_badge.is_none());
    let persisted: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
    assert_eq!(persisted["unread_task_ids"], json!([]));
    host2.push_app_state(PluginAppState {
        active_view: Some(format!("plugin:{TASK_BOARD}")),
        ..Default::default()
    });
    wait_for_change(&mut changes2, |c| *c == PluginChange::Badge).await;
    assert!(host2.snapshot(TASK_BOARD).unwrap().rail_badge.is_none());

    assert!(host2.stop_all().await.is_empty());
}

fn run_task_board(frames: &[Value], validator: &jsonschema::Validator) -> Vec<Value> {
    use std::io::Write;

    let mut child = std::process::Command::new("python3")
        .arg(plugins_root().join("task-board/main.py"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        let shutdown = json!({"event": "host.shutdown", "params": {}});
        for frame in frames.iter().chain(std::iter::once(&shutdown)) {
            validator.validate(frame).unwrap();
            writeln!(stdin, "{frame}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| {
            let wire: Value = serde_json::from_str(line).unwrap();
            serde_json::from_value::<RpcFrame>(wire.clone())
                .unwrap_or_else(|err| panic!("帧无法解析为 v3 RpcFrame：{err}\n{wire}"));
            validator
                .validate(&wire)
                .unwrap_or_else(|err| panic!("帧不符合 v3 Schema：{err}\n{wire}"));
            assert_ne!(wire["event"], "app.log", "{wire}");
            wire
        })
        .collect()
}

fn roots<'a>(frames: &'a [Value], slot: &'static str) -> impl Iterator<Item = &'a Value> {
    frames
        .iter()
        .filter(move |frame| frame["event"] == "ui.render" && frame["params"]["slot"] == slot)
        .map(|frame| &frame["params"]["root"])
}

fn lane<'a>(root: &'a Value, status: &str) -> &'a Value {
    objects(root)
        .find(|node| node["key"] == format!("kanban-col-{status}"))
        .unwrap()
}

fn lane_task_ids<'a>(root: &'a Value, status: &str) -> Vec<&'a str> {
    objects(lane(root, status))
        .filter_map(|node| node["drag_payload"]["task_id"].as_str())
        .collect()
}

fn task_board_init(data_dir: &Path, workspaces: Value, sessions: Value) -> Value {
    json!({
        "event": "host.init",
        "params": {
            "protocol_version": 3,
            "host_version": "0.1.0",
            "plugin_id": TASK_BOARD,
            "settings": {},
            "data_dir": data_dir,
            "cache_dir": data_dir,
            "app": { "theme": "dark" },
            "snapshot": { "workspaces": workspaces, "sessions": sessions, "accounts": [], "runners": [] }
        }
    })
}

fn rail_badge_counts(frames: &[Value]) -> Vec<u64> {
    frames
        .iter()
        .filter(|frame| frame["event"] == "ui.set_badge" && frame["params"]["target"] == "rail")
        .map(|frame| frame["params"]["count"].as_u64().unwrap())
        .collect()
}

#[test]
fn task_board_wave_two_frames_and_lane_order_survive_restart() {
    let manifest_schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-manifest-v3.schema.json"
    ))
    .unwrap();
    let manifest: Value =
        toml::from_str(include_str!("../../../plugins/task-board/plugin.toml")).unwrap();
    jsonschema::draft202012::new(&manifest_schema)
        .unwrap()
        .validate(&manifest)
        .unwrap();
    assert_eq!(manifest["entries"]["rail"]["main_layout"], "fixed");

    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("tasks.json");
    let legacy_tasks = json!({
        "schema_version": 1,
        "unread_count": 19,
        "tasks": [
            {"id":"a","content":"待办 A","status":"todo","assignee":"dot","updated_at_ms":1},
            {"id":"b","content":"进行中 B","status":"in_progress","updated_at_ms":2},
            {"id":"c","content":"进行中 C","status":"in_progress","updated_at_ms":1},
            {"id":"d","content":"待办 D","status":"todo","source":"mcp:隐藏来源","updated_at_ms":2},
            {"id":"e","content":"待确认 E","status":"needs_input","session_id":"linked-session","updated_at_ms":1},
            {"id":"f","content":"已完成 F","status":"done","session_id":"missing-session","updated_at_ms":1}
        ]
    });
    fs::write(&store_path, legacy_tasks.to_string()).unwrap();
    let init = task_board_init(
        temp.path(),
        json!([]),
        json!([{
            "id": "linked-session", "title": "关联合成会话", "workspace_id": "ws",
            "runner_id": "codex", "origin": {"type":"local"}, "has_bot_prompt": false,
            "status": "running", "unread": false, "created_at_ms": 1, "updated_at_ms": 1
        }]),
    );
    let action = |id, payload: Value| {
        json!({
            "event": "ui.action",
            "params": { "action_id": id, "origin": "desktop", "source": "slot", "slot": "main_view", "payload": payload }
        })
    };
    let drop = |task, status, before: Option<&str>| {
        action(
            "move_task_drop",
            json!({
                "drag": { "task_id": task },
                "drop": { "status": status, "before_task_id": before }
            }),
        )
    };

    let frames = run_task_board(
        &[
            init.clone(),
            json!({"event":"ui.slot_state","params":{"slot":"main_view","visible":true}}),
            drop("a", "in_progress", Some("c")),
            drop("d", "in_progress", None),
            drop("d", "in_progress", Some("b")),
            drop("b", "in_progress", None),
            drop("c", "in_progress", Some("c")),
            action("quick_add", json!({"value":"验证协议帧校验"})),
            action("filter_status", json!({"status":"in_progress"})),
            action("filter_status", json!({"status":"all"})),
            action("set_view", json!({"value":"list"})),
            action("select_task", json!({"task_id":"f"})),
            action("open_session", json!({"session_id":"linked-session"})),
            action("open_session", json!({"session_id":"missing-session"})),
        ],
        &validator,
    );

    for method in ["mcp.register_tools", "mcp.register_resources"] {
        assert!(frames.iter().any(|frame| frame["method"] == method));
    }
    assert!(frames.iter().any(|frame| {
        frame["event"] == "app.toast"
            && frame["params"]["message"]
                .as_str()
                .unwrap()
                .contains("已不存在")
    }));
    assert!(frames.iter().any(|frame| frame["method"] == "app.navigate"
        && frame["params"] == json!({"view":"command","session_id":"linked-session"})));
    let main_views: Vec<_> = roots(&frames, "main_view").collect();
    assert_eq!(main_views.len(), 10, "拖到自身卡片时应忽略");
    let board = main_views[0];
    assert_eq!(board["kind"], "column");
    assert_eq!(board["grow"], true);
    let toolbar = &board["children"][0];
    let grid = &board["children"][1];
    assert_eq!(grid["columns"], 4);
    assert_eq!(grid["min_column_width"], 168.0);
    assert_eq!(grid["grow"], true);

    for (status, tone) in [
        ("todo", "muted"),
        ("in_progress", "info"),
        ("needs_input", "warning"),
        ("done", "success"),
    ] {
        let lane = lane(board, status);
        assert_eq!(lane["kind"], "box");
        assert_eq!(lane["grow"], true);
        let group = objects(main_views[8])
            .find(|node| node["key"] == format!("list-group-box-{status}"))
            .unwrap();
        for region in [lane, group] {
            assert_eq!(region["surface"], "lane");
            assert_eq!(region["border"], true);
            assert_eq!(region["tone"], tone);
        }
        let count = lane_task_ids(board, status).len().to_string();
        assert_eq!(lane["children"][0]["children"][2]["value"], count);
        let status_dot = objects(lane).find(|node| node["kind"] == "dot").unwrap();
        assert_eq!(status_dot["tone"], tone);
        assert_eq!(status_dot["pulse"], status == "in_progress");
        assert_eq!(lane["drop_accept"], "task_card");
        assert_eq!(lane["drop_action_id"], "move_task_drop");
        assert_eq!(
            lane["drop_payload"],
            json!({"status": status, "before_task_id": null})
        );
        assert!(
            objects(lane).any(|node| node["key"] == format!("kanban-scroll-{status}")
                && node["kind"] == "scroll"
                && node["grow"] == true)
        );

        for card in objects(lane).filter(|node| node["drag_type"] == "task_card") {
            let id = &card["drag_payload"]["task_id"];
            assert_eq!(card["drop_accept"], "task_card");
            assert_eq!(card["drop_action_id"], "move_task_drop");
            assert_eq!(
                card["drop_payload"],
                json!({"status": status, "before_task_id": id})
            );
            assert!(
                card.get("height").is_none(),
                "卡片高度应自适应正文与会话链接"
            );
            let footer = card["children"].as_array().unwrap().last().unwrap();
            let actions = footer["children"].as_array().unwrap().last().unwrap();
            assert_eq!(actions["kind"], "row");
            assert_eq!(actions["reveal_on_hover"], true);
            assert!(card["action_id"].is_null());
            let title = objects(&card["children"][0])
                .find(|node| node["kind"] == "text")
                .unwrap();
            assert_eq!(title["max_lines"], 2);
            assert_eq!(
                objects(&card["children"][0])
                    .any(|node| node["kind"] == "dot" && node["pulse"] == true),
                status == "in_progress"
            );
            assert!(card.get("tone").is_none());
            let buttons: Vec<_> = objects(actions)
                .filter(|node| node["kind"] == "button" && node["action_id"] != "open_session")
                .collect();
            assert_eq!(buttons.len(), 2);
            for (button, (action, icon, label)) in buttons.into_iter().zip([
                ("edit_task", "pencil", "编辑"),
                ("delete_task", "trash-2", "删除"),
            ]) {
                assert_eq!(button["action_id"], action);
                assert_eq!(button["payload"]["task_id"], *id);
                assert_eq!(button["icon"], icon);
                assert_eq!(button["label"], label);
                assert_eq!(button["tone"], "ghost");
                assert_eq!(button["size"], "xs");
                assert_eq!(button["icon_only"], true);
            }
        }
    }
    for root in main_views.iter().copied() {
        assert!(!objects(root).any(|node| node["action_id"] == "new_task"));
        assert!(objects(root).all(|node| node["action_id"] != "move_status"
            && node["tone"] != "bot"
            && node["label"] != "dot"
            && node["label"] != "隐藏来源"));
        assert!(objects(root)
            .filter(|node| node["action_id"] == "open_session")
            .all(|node| node["kind"] == "button"
                && node["payload"]["session_id"] == "linked-session"));
    }
    assert!(roots(&frames, "left_sidebar")
        .all(|root| objects(root).all(|node| node["action_id"] != "new_task")));
    assert_eq!(toolbar["children"][1]["action_id"], "search");
    assert_eq!(
        toolbar["children"][0]["children"][0]["action_id"],
        "set_view"
    );
    assert_eq!(toolbar["children"][0]["children"][1]["value"], "6 项");
    assert_eq!(
        main_views[6]["children"][0]["children"][0]["children"][1]["value"],
        "4 / 7 项"
    );
    for root in [board, main_views[8]] {
        assert_eq!(
            objects(root)
                .filter(|node| node["kind"] == "input" && node["action_id"] == "quick_add")
                .count(),
            1
        );
    }
    let selected = objects(main_views[9])
        .find(|node| node["key"] == "task-row-f")
        .unwrap();
    assert_eq!(selected["direction"], "row");
    assert_eq!(selected["children"][0]["action_id"], "select_task");
    let detail = &selected["children"][1];
    assert_eq!(detail["key"], "selected-detail-f");
    assert_eq!(detail["kind"], "row");
    let status = objects(detail)
        .find(|node| node["action_id"] == "change_selected_status")
        .unwrap();
    assert_eq!(status["selected"], "done");
    for action in ["edit_task", "delete_task"] {
        assert!(objects(detail)
            .any(|node| node["action_id"] == action && node["payload"]["task_id"] == "f"));
    }

    assert_eq!(lane_task_ids(board, "todo"), ["d", "a"]);
    assert_eq!(lane_task_ids(main_views[1], "in_progress"), ["b", "a", "c"]);
    assert_eq!(
        lane_task_ids(main_views[2], "in_progress"),
        ["b", "a", "c", "d"]
    );
    assert_eq!(
        lane_task_ids(main_views[3], "in_progress"),
        ["d", "b", "a", "c"]
    );
    assert_eq!(
        lane_task_ids(main_views[4], "in_progress"),
        ["d", "a", "c", "b"]
    );
    assert!(lane_task_ids(main_views[4], "todo").is_empty());
    assert!(main_views[5].to_string().contains("验证协议帧校验"));
    assert_eq!(
        main_views[6]["children"][1]["key"],
        "kanban-col-in_progress"
    );
    assert!(objects(main_views[6])
        .any(|node| node["key"] == "kanban-scroll-in_progress" && node["grow"] == true));
    for view in [board, main_views[9]] {
        let deleted = objects(view)
            .find(|node| node["kind"] == "text" && node["value"] == "会话已删除")
            .unwrap();
        assert_eq!(deleted["tone"], "muted");
        assert!(deleted["action_id"].is_null());
    }

    assert_eq!(rail_badge_counts(&frames), [0; 11]);
    let mut persisted: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
    let new_task_id = &persisted["tasks"][0]["id"];
    assert_eq!(persisted["unread_count"], 0);
    persisted["unread_task_ids"] = json!(["a", "d", "a", new_task_id, "missing-task", 42, {}]);
    fs::write(&store_path, persisted.to_string()).unwrap();
    let restarted = run_task_board(
        &[
            init,
            json!({"event":"settings.updated","params":{"settings":{"show_rail_badge":false}}}),
            json!({"event":"settings.updated","params":{"settings":{"show_rail_badge":true}}}),
            json!({"event":"ui.slot_state","params":{"slot":"main_view","visible":true}}),
        ],
        &validator,
    );
    let restored_board = roots(&restarted, "main_view").next().unwrap();
    assert_eq!(roots(&restarted, "main_view").count(), 1);
    assert_eq!(
        lane_task_ids(restored_board, "in_progress"),
        ["d", "a", "c", "b"]
    );
    assert_eq!(rail_badge_counts(&restarted), [3, 0, 3, 0]);
    let persisted: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
    assert_eq!(persisted["unread_count"], 0);
    assert_eq!(persisted["unread_task_ids"], json!([]));
}

#[test]
fn task_board_focus_follows_visible_selection_and_workspace_filter() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join("tasks.json"),
        json!({"schema_version":2,"tasks":[
            {"id":"a","content":"关联会话","status":"todo","session_id":"s"},
            {"id":"b","content":"跨工作区关联","status":"todo","workspace_id":"b","session_id":"s"}
        ]})
        .to_string(),
    )
    .unwrap();
    let workspace = |id| json!({"id":id,"name":id,"path":temp.path(),"access_mode":"read_only"});
    let action = |id, payload| {
        json!({"event":"ui.action","params":{
            "action_id":id,"origin":"desktop","source":"slot","slot":"main_view","payload":payload
        }})
    };
    let select = |id| action("select_task", json!({"task_id":id}));
    let filter = |id| action("filter_workspace", json!({"value":id}));
    let frames = run_task_board(
        &[
            task_board_init(
                temp.path(),
                json!([workspace("a"), workspace("b")]),
                json!([{
                    "id":"s","title":"会话","workspace_id":"a","runner_id":"codex","origin":{"type":"local"},
                    "has_bot_prompt":false,"status":"running","unread":false,"created_at_ms":1,"updated_at_ms":1
                }]),
            ),
            json!({"event":"ui.slot_state","params":{"slot":"main_view","visible":true}}),
            action("set_view", json!({"value":"list"})),
            select("b"),
            select("b"),
            select("a"),
            select("a"),
            filter("a"),
            select("a"),
            filter("b"),
            filter("all"),
            json!({"event":"core.session_deleted","params":{"session_id":"s"}}),
            select("b"),
            json!({"event":"core.workspace_changed","params":{"workspaces":[workspace("a")]}}),
        ],
        &validator,
    );
    let empty = json!({"workspace_id":null,"session_id":null,"runner_ids":[]});
    let linked = json!({"workspace_id":"a","session_id":"s","runner_ids":[]});
    let a = json!({"workspace_id":"a","session_id":null,"runner_ids":[]});
    let b = json!({"workspace_id":"b","session_id":null,"runner_ids":[]});
    let contexts: Vec<_> = frames
        .iter()
        .filter(|f| f["method"] == "app.set_view_context")
        .map(|f| &f["params"])
        .collect();
    assert_eq!(
        contexts,
        [&empty, &b, &empty, &linked, &empty, &a, &linked, &b, &linked, &empty, &b, &empty]
    );
}

#[test]
fn task_board_unread_tracks_active_session_changes_and_removes_cleared_tasks() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("tasks.json");
    let tasks = json!({"schema_version": 2, "tasks": [
        {"id":"active","content":"进行中任务","status":"in_progress","session_id":"active-session"},
        {"id":"done","content":"已完成任务","status":"done","session_id":"reused-session"},
        {"id":"edited","content":"待编辑任务","status":"todo"}
    ]});
    fs::write(&store_path, tasks.to_string()).unwrap();
    let session = |id: &str, title: &str, workspace_id: &str, status: &str| {
        json!({
            "id": id, "title": title, "workspace_id": workspace_id,
            "runner_id": "codex", "origin": {"type":"local"}, "has_bot_prompt": false,
            "status": status, "unread": false, "created_at_ms": 1, "updated_at_ms": 1
        })
    };
    let workspace = |id: &str, name: &str| json!({"id": id, "name": name, "path": temp.path(), "access_mode": "read_only"});
    let session_updated =
        |session: Value| json!({"event":"core.session_updated","params":{"session":session}});
    let visible =
        |visible| json!({"event":"ui.slot_state","params":{"slot":"main_view","visible":visible}});
    let mcp = |name: &str, arguments: Value| {
        json!({"id": name, "method": "mcp.call_tool", "params": {
            "call_id": name, "caller": "dot", "caller_target":"bots", "tool_name": name, "arguments": arguments
        }})
    };
    let active =
        |title, workspace_id, status| session("active-session", title, workspace_id, status);
    let reused = |status| session("reused-session", "复用会话", "ws", status);
    let deleted = json!({"event":"core.session_deleted","params":{"session_id":"active-session"}});
    let frames = run_task_board(
        &[
            task_board_init(
                temp.path(),
                json!([workspace("ws", "工作区"), workspace("other", "另一工作区")]),
                json!([active("关联会话", "ws", "running"), reused("completed")]),
            ),
            mcp(
                "update_task",
                json!({
                    "task_id":"edited", "content":"已编辑内容", "assignee":"codex",
                    "session_id":"other-session", "workspace_id":"other", "status":"todo"
                }),
            ),
            session_updated(active("会话改名", "ws", "running")),
            session_updated(active("会话改名", "other", "running")),
            json!({"event":"core.workspace_changed","params":{"workspaces":[workspace("ws", "工作区"), workspace("other", "工作区改名")]}}),
            session_updated(reused("running")),
            session_updated(reused("completed")),
            session_updated(active("会话改名", "other", "completed")),
            session_updated(active("会话改名", "other", "running")),
            deleted.clone(),
            visible(true),
            json!({"event":"app.changed","params":{"app":{"theme":"dark","active_view":"command"}}}),
            session_updated(active("会话改名", "other", "running")),
            visible(false),
            deleted,
            mcp("update_task", json!({"task_id":"active", "status":"done"})),
            mcp("clear_completed", json!({})),
        ],
        &validator,
    );
    assert_eq!(
        rail_badge_counts(&frames),
        [
            0, 0, 0, 0, 0, 0, 0, // 非状态变化和已完成任务的会话复用。
            1, 1, 1, // 同一进行中任务的会话状态变化及删除。
            0, 0, // 进入面板清零，可见期间的会话变化也不计未读。
            1, 1,
            0, // 会话删除可单独标记未读，清理已完成任务后移除该标记。
        ]
    );
    let visible_views: Vec<_> = roots(&frames, "main_view").collect();
    assert_eq!(visible_views.len(), 2);
    assert!(objects(visible_views[0]).any(|node| node["value"] == "会话已删除"));
    assert!(roots(&frames, "left_sidebar").count() > visible_views.len());
    let persisted: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
    assert_eq!(persisted["unread_task_ids"], json!([]));
    let tasks = persisted["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["id"], "edited");
    assert_eq!(tasks[0]["content"], "已编辑内容");
    assert_eq!(tasks[0]["assignee"], "codex");
    assert_eq!(tasks[0]["session_id"], "other-session");
    assert_eq!(tasks[0]["workspace_id"], "other");
}
