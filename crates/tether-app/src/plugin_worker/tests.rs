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
async fn stopped_plugin_stays_disabled_until_started_again() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    // 旧版设置只含清单声明的字段。
    fs::write(&path, r#"{"usage-panel":{"show_footer":false}}"#).unwrap();
    let open = || {
        let path = path.clone();
        let runtime = TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap();
        PluginWorker::start(Arc::new(runtime), None, move |runtime, bridge| {
            Ok(PluginHost::discover_in_with_settings_and_bridge(
                runtime,
                [concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins")],
                tether_plugins::settings::PluginSettingsStore::new(
                    &path,
                    Arc::new(tether_plugins::settings::MemorySecretStore::default()),
                ),
                bridge,
            ))
        })
        .unwrap()
    };
    let manage = async |worker: &PluginWorker, operation| {
        timeout(WAIT, worker.manage(operation).unwrap())
            .await
            .unwrap()
            .unwrap()
    };
    let check = async |app: &mut PluginStartup, scan, enabled| {
        let catalog = timeout(WAIT, app.updates.wait_for(|catalog| catalog.scan == scan))
            .await
            .unwrap()
            .unwrap();
        let example = &catalog.plugins["hello-status"];
        assert_eq!(example.enabled, enabled);
        assert_eq!(
            example.state,
            if enabled {
                PluginState::Running
            } else {
                PluginState::Stopped
            }
        );
        assert_eq!(example.pid.is_some(), enabled);
        assert_eq!(catalog.plugins["usage-panel"].state, PluginState::Running);
        assert_eq!(
            catalog.plugins["usage-panel"].settings_values["show_footer"],
            false
        );
    };
    let close = |app: PluginStartup| {
        drop(app.worker);
        app.stopped.recv_timeout(WAIT).unwrap();
    };

    let mut app = open();
    check(&mut app, 1, true).await;
    let id = "hello-status".to_owned();
    manage(&app.worker, PluginOperation::SetEnabled(id.clone(), false))
        .await
        .unwrap();
    let catalog = timeout(
        WAIT,
        app.updates.wait_for(|c| !c.plugins["hello-status"].enabled),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(catalog.plugins["hello-status"].state, PluginState::Stopped);
    drop(catalog);
    close(app);

    let mut app = open();
    check(&mut app, 1, false).await;
    manage(&app.worker, PluginOperation::SetEnabled(id, true))
        .await
        .unwrap();
    timeout(
        WAIT,
        app.updates
            .wait_for(|c| c.plugins["hello-status"].state == PluginState::Running),
    )
    .await
    .unwrap()
    .unwrap();
    close(app);

    let mut app = open();
    check(&mut app, 1, true).await;
    close(app);
}

#[tokio::test]
async fn worker_bridges_real_slot_renders_actions_and_session_events_and_cleans_up() {
    let directory = tempfile::tempdir().unwrap();
    let plugin_dir = directory.path().join(ID);
    fs::create_dir(&plugin_dir).unwrap();
    fs::write(
        plugin_dir.join("plugin.toml"),
        r#"
protocol_version = 3
id = "bridge-test"
name = "桥接测试"
version = "1.0"
entry = "python3 main.py"
slots = ["right_panel"]
subscribe = ["session_events"]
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
    notify('ui.render', slot='right_panel', root={'kind':'text','value':text})
    notify('ui.set_status_items', items=[{'id':'count','label':text}])

def notify(event, **params):
    print(json.dumps(dict(event=event,params=params)),flush=True)

for raw in sys.stdin:
    frame = json.loads(raw)
    event, msg = frame.get('event'), frame.get('params', {})
    if event == 'host.init':
        render(Path('version.txt').read_text())
    elif event == 'ui.action':
        render(msg['action_id'] + ': ' + msg['payload']['value'])
        print(json.dumps(dict(id='toast-1',method='app.toast',params={'message':msg['origin']+':'+msg['source']+':'+msg['slot']})),flush=True)
    elif event == 'core.session_event' and msg['event']['kind']['type'] == 'prompt':
        render(msg['event']['kind']['text'])
    elif event == 'host.shutdown':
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
        calls,
    } = PluginWorker::start(runtime.clone(), None, move |runtime, bridge| {
        Ok(PluginHost::discover_in_with_settings_and_bridge(
            runtime,
            [&root],
            tether_plugins::settings::PluginSettingsStore::new(
                root.join("settings.json"),
                Arc::new(settings()),
            ),
            bridge,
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
    let call = timeout(WAIT, calls.recv()).await.unwrap().unwrap();
    assert_eq!(call.plugin, ID);
    assert_eq!(call.method, "app.toast");
    assert_eq!(call.params["message"], "desktop:status_item:right_panel");
    call.reply.send(Ok(json!({}))).unwrap();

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

    drop(worker);
    stopped.recv_timeout(WAIT).unwrap();
    let shutdowns = fs::read_to_string(plugin_dir.join("shutdowns.txt")).unwrap();
    assert_eq!(
        shutdowns.lines().collect::<Vec<_>>(),
        [initial.pid.unwrap().to_string()]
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
            ..RunnerInfo::default()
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

#[tokio::test]
async fn desktop_bridge_registers_bots_and_routes_config_and_lifecycle() {
    use tether_bots::{BotAdapter, BotConnectionState, MemorySecretStore};
    let directory = tempfile::tempdir().unwrap();
    let manager = Arc::new(
        BotManager::open(
            directory.path().join("bots.json"),
            Arc::new(MemorySecretStore::default()),
            Vec::<Arc<dyn BotAdapter>>::new(),
        )
        .unwrap(),
    );
    let (calls, _) = unbounded();
    let bridge = DesktopBridge {
        manager: Some(manager.clone()),
        calls,
    };
    let spec = serde_json::from_value(json!({
        "id":"sample","display_name":"动态 Bot","web_url":"https://example.invalid",
        "fields":[{"id":"port","kind":"port","label":"端口","default":"42"},{"id":"token","label":"密钥","secret":true}]
    })).unwrap();
    let mut registry = manager.subscribe_adapters();
    bridge
        .register_plugin_bot("owner", spec, None, None)
        .unwrap();
    registry.changed().await.unwrap();
    let list = bridge
        .call_bots("owner", "bots.list", Value::Null)
        .await
        .unwrap();
    assert_eq!(list["bots"][0]["display_name"], "动态 Bot");
    let params = json!({"bot_id":"sample","values":{"token":"测试值","port":43}});
    bridge
        .call_bots("owner", "bots.set_config", params)
        .await
        .unwrap();
    let bot = json!({"bot_id":"sample"});
    let config = bridge
        .call_bots("owner", "bots.get_config", bot.clone())
        .await
        .unwrap();
    assert_eq!(config["values"], json!({"port":43}));
    assert_eq!(config["configured_secrets"], json!(["token"]));
    bridge
        .call_bots("owner", "bots.connect", bot.clone())
        .await
        .unwrap();
    assert_eq!(manager.statuses()[0].state, BotConnectionState::LocalReady);
    bridge
        .call_bots("owner", "bots.disconnect", bot)
        .await
        .unwrap();
    assert_eq!(
        manager.statuses()[0].state,
        BotConnectionState::Disconnected
    );
}
