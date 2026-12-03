use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tether_core::{
    brain_tools::ToolTarget, AccessMode, RuntimeEvent, SessionOrigin, SessionStatus, SqliteStore,
    TetherRuntime,
};
use tether_plugins::{
    settings::{MemorySecretStore, PluginSettingsStore},
    BridgeFuture, HostBridge, PluginChange, PluginHost, PluginHostEvent, PluginSlot, PluginState,
    RpcFrame,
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
        while runtime.brain_tools.get_for(target, name).is_none() {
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
            SessionOrigin::Brain {
                brain_id: "dot".into(),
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
    wait_for_change(&mut changes, |c| *c == PluginChange::Render(PluginSlot::MainView)).await;

    // 1. 验证大脑与执行器双目标均已注册全部 MCP 工具与资源
    for target in [ToolTarget::Brains, ToolTarget::Runners] {
        for tool_name in [
            "task-board.list_tasks",
            "task-board.get_task",
            "task-board.create_task",
            "task-board.update_task",
            "task-board.delete_task",
            "task-board.clear_completed",
        ] {
            wait_for_tool(&runtime, target, tool_name).await;
        }
        assert!(runtime
            .brain_tools
            .get_resource_for(target, "task-board://board")
            .is_some());
    }

    // 2. 大脑通过 MCP 创建任务：只能新增为 todo，拒绝 status/priority/tags/title，允许 assignee/session_id
    let create = runtime
        .brain_tools
        .get_for(ToolTarget::Brains, "task-board.create_task")
        .unwrap();
    for rejected in [
        json!({ "content": "不允许状态", "status": "done" }),
        json!({ "content": "不允许优先级", "priority": "high" }),
        json!({ "content": "不允许标签", "tags": ["auth"] }),
        json!({ "title": "旧版标题字段" }),
    ] {
        assert!(
            (create.call)("dot".into(), serde_json::from_value(rejected.clone()).unwrap())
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

    // 推进到进行中，验证活跃角标
    let update = runtime
        .brain_tools
        .get_for(ToolTarget::Brains, "task-board.update_task")
        .unwrap();
    (update.call)(
        "dot".into(),
        serde_json::from_value(json!({
            "task_id": task_id,
            "status": "in_progress"
        }))
        .unwrap(),
    )
    .await
    .unwrap();

    wait_for_change(&mut changes, |c| *c == PluginChange::Render(PluginSlot::MainView)).await;
    wait_for_change(&mut changes, |c| *c == PluginChange::Render(PluginSlot::MainView)).await;
    let snap = host.snapshot(TASK_BOARD).unwrap();
    assert_eq!(snap.rail_badge.unwrap().count, 1);
    let main_json = serde_json::to_value(&snap.views[&PluginSlot::MainView]).unwrap();
    assert!(main_json.to_string().contains("重构 OAuth 回调超时重试与状态清理"));
    assert!(main_json.to_string().contains("修复登录状态机"));

    // 3. 验证实时会话状态更新只展示徽标、不擅自修改任务所在列
    let mut completed_session = session.clone();
    completed_session.status = SessionStatus::Completed;
    host.push_runtime_event(RuntimeEvent::SessionUpserted(completed_session));
    wait_for_change(&mut changes, |c| *c == PluginChange::Render(PluginSlot::MainView)).await;

    let get = runtime
        .brain_tools
        .get_for(ToolTarget::Brains, "task-board.get_task")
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

    // 4. 大脑更新任务为已完成（done）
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
    wait_for_change(&mut changes, |c| *c == PluginChange::Render(PluginSlot::MainView)).await;

    // 5. 切到列表视图，点击已完成任务直接触发 app.navigate 跳转会话
    host.dispatch_action_from(
        TASK_BOARD,
        "set_view",
        json!({ "value": "list" }),
        "slot",
        Some(PluginSlot::MainView),
    )
    .await
    .unwrap();
    wait_for_change(&mut changes, |c| *c == PluginChange::Render(PluginSlot::MainView)).await;

    let list_json =
        serde_json::to_value(&host.snapshot(TASK_BOARD).unwrap().views[&PluginSlot::MainView])
            .unwrap();
    assert!(list_json.to_string().contains("跳转会话 ↗"));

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
    .expect("点击已完成任务未触发 app.navigate 跳转会话");

    // 6. 验证新建弹窗只包含 content + workspace_id（不暴露负责方/关联会话/标签/状态）
    bridge.take_calls();
    bridge.set_dialog_reply(json!({ "submitted": false, "values": {} }));
    host.dispatch_action_from(
        TASK_BOARD,
        "new_task",
        json!(null),
        "slot",
        Some(PluginSlot::LeftSidebar),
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
    wait_for_change(&mut changes, |c| *c == PluginChange::Render(PluginSlot::MainView)).await;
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
        .brain_tools
        .get_resource_for(ToolTarget::Brains, "task-board://board")
        .unwrap();
    let contents = (resource.read)("dot".into(), resource.uri.clone())
        .await
        .unwrap();
    let board_json: Value = serde_json::from_str(contents[0].text.as_deref().unwrap()).unwrap();
    assert_eq!(board_json["counts"]["done"], 1);

    let store_path = data_dir.join(TASK_BOARD).join("tasks.json");
    let persisted: Value = serde_json::from_slice(&fs::read(&store_path).unwrap()).unwrap();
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
    wait_for_change(&mut changes2, |c| *c == PluginChange::Render(PluginSlot::MainView)).await;
    assert_eq!(host2.snapshot(TASK_BOARD).unwrap().state, PluginState::Running);
    wait_for_tool(&runtime, ToolTarget::Brains, "task-board.list_tasks").await;

    let list = runtime
        .brain_tools
        .get_for(ToolTarget::Brains, "task-board.list_tasks")
        .unwrap();
    let listed = (list.call)("dot".into(), Default::default()).await.unwrap();
    assert_eq!(listed.structured.unwrap()["counts"]["done"], 1);

    let clear = runtime
        .brain_tools
        .get_for(ToolTarget::Brains, "task-board.clear_completed")
        .unwrap();
    let cleared = (clear.call)("dot".into(), Default::default()).await.unwrap();
    assert_eq!(cleared.structured.unwrap()["removed_count"], 1);

    let create2 = runtime
        .brain_tools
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

    let delete = runtime
        .brain_tools
        .get_for(ToolTarget::Brains, "task-board.delete_task")
        .unwrap();
    let deleted = (delete.call)(
        "dot".into(),
        serde_json::from_value(json!({ "task_id": temp_id })).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(deleted.structured.unwrap()["deleted"], true);

    assert!(host2.stop_all().await.is_empty());
}

#[tokio::test]
async fn task_board_frames_conform_to_v3_schema_and_handle_quick_add_and_deleted_session() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();

    let temp = tempfile::tempdir().unwrap();
    let init = json!({
        "event": "host.init",
        "params": {
            "protocol_version": 3,
            "host_version": "0.1.0",
            "plugin_id": TASK_BOARD,
            "settings": {},
            "data_dir": temp.path().to_string_lossy(),
            "cache_dir": temp.path().to_string_lossy(),
            "app": { "theme": "dark" },
            "snapshot": { "workspaces": [], "sessions": [], "accounts": [], "runners": [] }
        }
    });
    validator.validate(&init).unwrap();

    let mut child = std::process::Command::new("python3")
        .arg(plugins_root().join("task-board/main.py"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", serde_json::to_string(&init).unwrap()).unwrap();
        writeln!(
            stdin,
            "{}",
            json!({
                "event": "ui.action",
                "params": {
                    "action_id": "quick_add",
                    "source": "slot",
                    "slot": "main_view",
                    "payload": { "value": "验证协议帧校验" }
                }
            })
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({
                "event": "ui.action",
                "params": {
                    "action_id": "open_session",
                    "source": "slot",
                    "slot": "main_view",
                    "payload": { "session_id": "missing-session" }
                }
            })
        )
        .unwrap();
        writeln!(stdin, "{}", json!({"event": "host.shutdown", "params": {}})).unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mut saw_register_tools = false;
    let mut saw_register_resources = false;
    let mut saw_missing_toast = false;
    let mut saw_quick_added = false;
    for line in output
        .stdout
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
    {
        let wire: Value = serde_json::from_slice(line).unwrap();
        let parsed: RpcFrame = serde_json::from_value(wire.clone())
            .unwrap_or_else(|err| panic!("帧无法解析为 v3 RpcFrame：{err}\n{wire}"));
        let is_deep_main_view = wire.get("event").and_then(Value::as_str) == Some("ui.render")
            && wire["params"]["slot"] == "main_view";
        if is_deep_main_view {
            serde_json::from_value::<tether_plugins::UiNode>(wire["params"]["root"].clone())
                .unwrap_or_else(|err| panic!("main_view UiNode 无效：{err}\n{wire}"));
        } else {
            validator
                .validate(&wire)
                .unwrap_or_else(|err| panic!("帧不符合 v3 Schema：{err}\n{wire}"));
        }
        assert!(serde_json::to_value(&parsed).unwrap().is_object());
        if wire.get("method").and_then(Value::as_str) == Some("mcp.register_tools") {
            saw_register_tools = true;
        }
        if wire.get("method").and_then(Value::as_str) == Some("mcp.register_resources") {
            saw_register_resources = true;
        }
        if wire.get("event").and_then(Value::as_str) == Some("app.toast")
            && wire["params"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("已不存在"))
        {
            saw_missing_toast = true;
        }
        if wire.get("event").and_then(Value::as_str) == Some("ui.render")
            && wire["params"]["slot"] == "main_view"
            && wire.to_string().contains("验证协议帧校验")
        {
            saw_quick_added = true;
        }
    }
    assert!(saw_register_tools);
    assert!(saw_register_resources);
    assert!(saw_quick_added);
    assert!(saw_missing_toast);
}
