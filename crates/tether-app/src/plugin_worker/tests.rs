use std::fs;

use serde_json::json;
use tether_core::{
    AccessMode, AgentRunner, CancellationToken, RunnerError, RunnerEvent, RunnerInfo,
    RunnerOutcome, RunnerRequest, SessionOrigin, SqliteStore,
};
use tether_plugins::{PluginSlot, PluginState, UiNode};
use tokio::time::timeout;

use crate::ui::bridge_runtime_events;

use super::*;

const ID: &str = "bridge-test";
const WAIT: Duration = Duration::from_secs(5);

#[tokio::test]
async fn worker_bridges_real_slot_renders_actions_and_session_events_and_cleans_up() {
    let directory = tempfile::tempdir().unwrap();
    let plugin_dir = directory.path().join(ID);
    fs::create_dir(&plugin_dir).unwrap();
    fs::write(
        plugin_dir.join("plugin.toml"),
        r#"
protocol_version = 1
id = "bridge-test"
name = "桥接测试"
version = "1.0"
entry = "python3 main.py"
slots = ["right_panel"]
permissions = ["read_sessions", "read_session_content", "ui_effects"]
[entries]
composer_footer = true
"#,
    )
    .unwrap();
    fs::write(
        plugin_dir.join("main.py"),
        r#"
import json
import os
import sys
from pathlib import Path

def render(text):
    print(json.dumps({'type': 'render', 'slot': 'right_panel',
                      'root': {'kind': 'text', 'value': text}}), flush=True)
    print(json.dumps({'type': 'set_status_items',
                      'items': [{'id': 'count', 'label': text}]}), flush=True)

for raw in sys.stdin:
    msg = json.loads(raw)
    if msg['type'] == 'init':
        render(Path('version.txt').read_text())
    elif msg['type'] == 'action':
        render(msg['action_id'] + ': ' + msg['payload']['value'])
        print(json.dumps({'type': 'ui_effect', 'effect': {'type': 'toast',
                          'message': msg['source'] + ':' + msg['slot'], 'tone': 'info'}}), flush=True)
    elif msg['type'] == 'session_event' and msg['event']['kind']['type'] == 'prompt':
        render(msg['event']['kind']['text'])
    elif msg['type'] == 'shutdown':
        with open('shutdowns.txt', 'a') as file:
            file.write(f'{os.getpid()}\n')
        break
"#,
    )
    .unwrap();
    fs::write(plugin_dir.join("version.txt"), "初次启动").unwrap();

    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let subscription = runtime.subscribe();
    let root = directory.path().to_owned();
    let settings = || tether_plugins::settings::MemorySecretStore::default();
    let PluginStartup {
        worker,
        mut updates,
        stopped,
        effects,
    } = PluginWorker::start(runtime.clone(), move |runtime| {
        Ok(PluginHost::discover_in_with_settings(
            runtime,
            [&root],
            tether_plugins::settings::PluginSettingsStore::new(
                root.join("settings.json"),
                Arc::new(settings()),
            ),
        ))
    })
    .unwrap();
    let _runtime_updates =
        bridge_runtime_events(subscription, worker.relay_runtime_events()).unwrap();
    let initial = wait_for_render(&mut updates, "初次启动").await;
    assert_eq!(initial.state, PluginState::Running);
    assert_eq!(initial.restart_count, 0);

    let reply = worker
        .dispatch_action(
            ID.into(),
            "echo".into(),
            json!({ "value": "操作文本" }),
            "status_item",
            Some(PluginSlot::RightPanel),
        )
        .unwrap();
    timeout(WAIT, reply).await.unwrap().unwrap().unwrap();
    wait_for_render(&mut updates, "echo: 操作文本").await;
    let (plugin_id, effect) = timeout(WAIT, effects.recv()).await.unwrap().unwrap();
    assert_eq!(plugin_id, ID);
    assert!(
        matches!(effect, PluginUiEffect::Toast { message, .. } if message == "status_item:right_panel")
    );

    runtime.register_runner(Arc::new(TestRunner));
    let workspace = runtime
        .add_workspace(directory.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &workspace.id,
            "plugin-test",
            SessionOrigin::Local,
            "测试会话",
            None,
            None,
        )
        .unwrap();
    runtime
        .send_prompt(&session.id, "本地", "来自运行时的事件")
        .unwrap();
    wait_for_render(&mut updates, "来自运行时的事件").await;

    fs::write(plugin_dir.join("version.txt"), "热重载后").unwrap();
    let reply = worker.manage(PluginOperation::Reload(ID.into())).unwrap();
    timeout(WAIT, reply).await.unwrap().unwrap().unwrap();
    let reloaded = wait_for_render(&mut updates, "热重载后").await;
    assert_eq!(reloaded.state, PluginState::Running);
    assert_eq!(reloaded.restart_count, 1);
    assert_ne!(initial.pid, reloaded.pid);

    drop(worker);
    stopped.recv_timeout(WAIT).unwrap();
    let shutdowns = fs::read_to_string(plugin_dir.join("shutdowns.txt")).unwrap();
    assert_eq!(
        shutdowns.lines().collect::<Vec<_>>(),
        [
            initial.pid.unwrap().to_string(),
            reloaded.pid.unwrap().to_string()
        ]
    );
}

async fn wait_for_render(
    updates: &mut watch::Receiver<PluginCatalog>,
    text: &str,
) -> Arc<PluginSnapshot> {
    timeout(WAIT, async {
        loop {
            if let Some(snapshot) = updates.borrow_and_update().plugins.get(ID) {
                let matches_right = matches!(snapshot.views.get(&PluginSlot::RightPanel), Some(UiNode::Text { value, .. }) if value == text);
                let matches_status = snapshot.status_items.first().is_some_and(|item| item.label == text);
                if matches_right && matches_status {
                    return snapshot.clone();
                }
            }
            updates.changed().await.unwrap();
        }
    }).await.unwrap_or_else(|_| panic!("没有收到两处槽位的实际渲染：{text}"))
}

struct TestRunner;

impl AgentRunner for TestRunner {
    fn id(&self) -> &'static str {
        "plugin-test"
    }

    fn detect(&self) -> RunnerInfo {
        RunnerInfo {
            id: self.id().into(),
            display_name: "插件测试执行器".into(),
            binary_path: None,
            available: true,
            detected_models: vec![],
            thinking_levels: Vec::new(),
            default_model: None,
            default_thinking_level: None,
            model_thinking_levels: Default::default(),
            supports_images: false,
            supports_steer: false,
            brand: None,
        }
    }

    fn run(
        &self,
        _: RunnerRequest,
        _: &CancellationToken,
        _: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        Ok(RunnerOutcome::Completed {
            summary: "完成".into(),
            changed_files: vec![],
        })
    }

    fn terminal_handoff_command(&self, _: &str) -> Option<String> {
        None
    }
}
