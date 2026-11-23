use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tether_core::{
    AccessMode, AgentRunner, CancellationToken, RunnerError, RunnerEvent, RunnerInfo,
    RunnerOutcome, RunnerRequest, SessionEvent, SessionEventKind, SessionOrigin, SqliteStore,
    TetherRuntime,
};
use tether_plugins::{PluginChange, PluginHost, PluginHostEvent, PluginSlot, PluginState, UiNode};
use tokio::{sync::broadcast, time::timeout};

const HELLO: &str = "hello-status";
const WAIT: Duration = Duration::from_secs(5);

#[tokio::test]
async fn python_example_renders_updates_reloads_and_stops() {
    let host = PluginHost::discover_in(runtime(), [example_root()]);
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

    host.broadcast_session_event(session_event());
    assert_example_render(&host, &mut changes, 1).await;
    host.dispatch_action(HELLO, "refresh", json!(null)).unwrap();
    assert_example_render(&host, &mut changes, 1).await;

    host.reload_plugin(HELLO).await.unwrap();
    assert_example_render(&host, &mut changes, 0).await;
    let reloaded = host.snapshot(HELLO).unwrap();
    let new_pid = reloaded.pid.unwrap();
    assert_ne!(new_pid, original);
    assert_eq!(reloaded.restart_count, 1);
    #[cfg(unix)]
    assert_gone(original).await;

    host.stop_plugin(HELLO).await.unwrap();
    let stopped = host.snapshot(HELLO).unwrap();
    assert_eq!(stopped.state, PluginState::Stopped);
    assert!(stopped.pid.is_none() && stopped.views.is_empty());
    #[cfg(unix)]
    assert_gone(new_pid).await;
    assert!(host.dispatch_action(HELLO, "refresh", json!(null)).is_err());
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
    let host = PluginHost::discover_in(runtime(), [example_root(), root.path().into()]);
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
        .any(|log| log.level == "error" && log.message.contains("NDJSON")));
    assert!(fault.pid.is_none());
    host.broadcast_session_event(session_event());
    assert_example_render(&host, &mut changes, 1).await;
    assert_eq!(host.snapshot(HELLO).unwrap().state, PluginState::Running);
    assert!(host.stop_all().await.is_empty());
}

#[tokio::test]
async fn gates_slots_and_session_permissions_and_rereads_the_manifest() {
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let runtime = runtime();
    let workspace = runtime
        .add_workspace(project.path(), AccessMode::ReadOnly)
        .unwrap();
    runtime.register_runner(Arc::new(SyntheticRunner));
    let script = r#"
import json
import sys

def emit(**value):
    print(json.dumps(value), flush=True)

for raw in sys.stdin:
    msg = json.loads(raw)
    if msg['type'] == 'init':
        print('{invalid', flush=True)
        for index in range(105):
            emit(type='log', level='info', message=str(index))
        print(' ' * (1024 * 1024 + 1) + '{"type":"render","slot":"status_bar","root":{"kind":"text","value":"oversized"}}', flush=True)
        emit(type='render', slot='right_panel', root={'kind': 'text', 'value': 'unlisted'})
        emit(type='start_session', workspace_id='WORKSPACE', runner_id='synthetic', prompt='插件指令')
        emit(type='render', slot='status_bar', root={'kind': 'text', 'value': msg['plugin_id']})
    elif msg['type'] == 'session_event':
        emit(type='log', level='info', message='received event')
    elif msg['type'] == 'action':
        emit(type='render', slot='status_bar', root={'kind': 'text', 'value': msg['payload']['value']})
    elif msg['type'] == 'shutdown':
        emit(type='log', level='info', message='received shutdown')
        break
"#.replace("WORKSPACE", &workspace.id);
    let manifest = write_plugin(root.path(), "guarded", &script);
    let host = PluginHost::discover_in(runtime.clone(), [root.path()]);
    let mut changes = host.subscribe();
    host.start_plugin("guarded").await.unwrap();
    wait_render(&mut changes, "guarded").await;
    let first = host.snapshot("guarded").unwrap();
    assert_eq!(first.views.len(), 1);
    assert_eq!(
        first.views[&PluginSlot::StatusBar],
        UiNode::Text {
            value: "guarded".into(),
            muted: false
        }
    );
    assert_eq!(first.logs.len(), 100);
    assert!(!first.logs.iter().any(|log| log.message == "0"));
    assert!(first
        .logs
        .iter()
        .any(|log| log.message.contains("start_sessions")));
    assert!(first
        .logs
        .iter()
        .any(|log| log.message.contains("RightPanel")));
    assert!(first.logs.iter().any(|log| log.message.contains("1 MiB")));
    assert!(runtime.list_sessions().unwrap().is_empty());

    host.broadcast_session_event(session_event());
    host.dispatch_action("guarded", "echo", json!({"value": "收到操作参数"}))
        .unwrap();
    wait_render(&mut changes, "guarded").await;
    let acted = host.snapshot("guarded").unwrap();
    assert_eq!(
        acted.views[&PluginSlot::StatusBar],
        UiNode::Text {
            value: "收到操作参数".into(),
            muted: false
        }
    );
    assert!(!acted.logs.iter().any(|log| log.message == "received event"));

    let updated = fs::read_to_string(&manifest).unwrap()
        + "permissions = ['start_sessions', 'read_sessions']\n";
    fs::write(&manifest, updated).unwrap();
    assert!(host.reload_all().await.is_empty());
    wait_render(&mut changes, "guarded").await;
    let sessions = runtime.list_sessions().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].origin, SessionOrigin::Local);
    assert!(runtime
        .list_session_events(&sessions[0].id)
        .unwrap()
        .iter()
        .any(
            |event| matches!(&event.kind, SessionEventKind::Prompt { sender, text, .. }
            if sender == "plugin:guarded" && text == "插件指令")
        ));

    assert!(host.stop_all().await.is_empty());
    let stopped = host.snapshot("guarded").unwrap();
    assert_eq!(stopped.state, PluginState::Stopped);
    assert!(stopped
        .logs
        .iter()
        .any(|log| log.message == "received shutdown"));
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
print(json.dumps({'type': 'render', 'slot': 'status_bar', 'root': {'kind': 'text', 'value': str(child.pid)}}), flush=True)
time.sleep(90)
"#,
    );
    let host = PluginHost::discover_in(runtime(), [root.path()]);
    let mut changes = host.subscribe();
    host.start_plugin("blocked").await.unwrap();
    wait_render(&mut changes, "blocked").await;
    let running = host.snapshot("blocked").unwrap();
    let UiNode::Text { value, .. } = &running.views[&PluginSlot::StatusBar] else {
        panic!("测试插件未报告后代进程 ID");
    };
    let descendant = value.parse().unwrap();
    host.dispatch_action("blocked", "fill_pipe", json!("a".repeat(2 * 1024 * 1024)))
        .unwrap();
    wait_change(&mut changes, "blocked", |change| matches!(change, PluginChange::State(PluginState::Crashed { message }) if message.contains("stdin"))).await;
    assert_gone(running.pid.unwrap()).await;
    assert_gone(descendant).await;
    assert!(host.stop_all().await.is_empty());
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
id = "{id}"
name = "{id}"
version = "0.1.0"
entry = 'python3 "main script.py"'
slots = ["status_bar"]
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
    wait_render(changes, HELLO).await;
    let rendered = host.snapshot(HELLO).unwrap();
    assert!(
        matches!(&rendered.views[&PluginSlot::RightPanel], UiNode::Card { children, .. }
        if children == &[
            UiNode::Text { value: format!("已收到会话事件：{count} 条"), muted: false },
            UiNode::Button { label: "刷新状态".into(), action_id: "refresh".into() },
        ])
    );
    assert_eq!(
        rendered.views[&PluginSlot::StatusBar],
        UiNode::Badge {
            label: format!("{count} 条会话事件"),
            tone: None,
        }
    );
}

async fn wait_render(changes: &mut broadcast::Receiver<PluginHostEvent>, id: &str) {
    wait_change(changes, id, |change| {
        *change == PluginChange::Render(PluginSlot::StatusBar)
    })
    .await;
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

struct SyntheticRunner;

impl AgentRunner for SyntheticRunner {
    fn id(&self) -> &'static str {
        "synthetic"
    }

    fn detect(&self) -> RunnerInfo {
        RunnerInfo {
            id: self.id().into(),
            display_name: "合成 Runner".into(),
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
        request: RunnerRequest,
        _: &CancellationToken,
        _: &mut dyn FnMut(RunnerEvent) -> Result<(), RunnerError>,
    ) -> Result<RunnerOutcome, RunnerError> {
        Ok(RunnerOutcome::Completed {
            summary: request.prompt,
            changed_files: vec![],
        })
    }

    fn terminal_handoff_command(&self, _: &str) -> Option<String> {
        None
    }
}
