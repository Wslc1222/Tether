use std::{fs, sync::Arc, time::Duration};
use tether_core::{AccessMode, SessionOrigin, SqliteStore, TetherRuntime};
use tether_plugins::{
    settings::{MemorySecretStore, PluginSettingsStore},
    PluginHost, PluginState,
};

// 执行器只处理宿主交付的工作。第二个插件通过 core.* 操作由宿主创建的会话。
const RUNNER: &str = r#"
import json, sys

def send(**frame):
    print(json.dumps(frame), flush=True)

def turn(ids, kind, **fields):
    send(event="runner.turn_event", params=dict(**ids, event=dict(type=kind, **fields)))

for line in sys.stdin:
    frame = json.loads(line)
    method = frame.get("event") or frame["method"]
    p = frame["params"]
    if method == "host.shutdown":
        break
    if method == "runner.detect":
        send(id=frame["id"], ok=True, result=dict(id="local", display_name="测试执行器", available=True,
             detected_models=["dynamic"], default_model="dynamic", default_thinking_level="high",
             model_thinking_levels={"dynamic":["low","high"]}, supports_steer=True))
    elif method == "runner.probe_account":
        send(id=frame["id"], ok=True, result=dict(runner_id="local", state="ok", message="测试账号", limits=[]))
    elif method == "runner.terminal_handoff":
        send(id=frame["id"], ok=True, result={"command":"demo resume " + p["external_session_id"]})
    elif method == "runner.run_turn":
        req = p["request"]
        ids = dict(runner_id=p["runner_id"], session_id=req["session_id"], request_id=req["request_id"])
        if req["prompt"] == "controls":
            turn(ids, "usage_updated", usage=dict(context=dict(used_tokens=25,window_tokens=100),updated_at_ms=1))
            turn(ids, "question_requested", question=dict(question_id="q", questions=[
                dict(id="name", prompt="名称？", allow_custom=True)]))
        elif req["prompt"] == "resume":
            turn(ids, "completed", summary="已恢复")
    elif method == "runner.steer":
        assert p["steer"]["prompt"] == "change"
        turn(ids, "steer_accepted", steer=p["steer"])
    elif method == "runner.control_response":
        response = p["response"]
        if response["type"] == "question":
            assert response["question_id"] == "q" and response["answers"][0]["custom_text"] == "Tether"
            turn(ids, "approval_requested", approval=dict(approval_id="a", title="允许？",
                 options=[dict(id="yes", label="允许", allow=True)]))
        else:
            assert response["approval_id"] == "a" and response["option_id"] == "yes"
            turn(ids, "completed", summary="已批准")
    elif method == "runner.cancel_turn":
        turn(ids, "cancelled")
"#;

const CLIENT: &str = r#"
import json, sys, time
from pathlib import Path

init = json.loads(sys.stdin.readline())["params"]
sequence = 0
def call(method, **params):
    global sequence
    sequence += 1
    print(json.dumps(dict(id=sequence, method="core."+method, params=params)), flush=True)
    for line in sys.stdin:
        reply = json.loads(line)
        if reply.get("id") == sequence:
            assert reply["ok"], (method, reply)
            return reply.get("result")
    raise EOFError(method)

def until(query):
    for _ in range(250):
        value = query()
        if value:
            return value
        time.sleep(.01)
    raise AssertionError(query)

rid = "provider.demo"
session = init["snapshot"]["sessions"][0]
sid = dict(session_id=session["id"])
ws = call("add_workspace", path=str(Path.cwd()))
wid = dict(workspace_id=ws["id"])
assert ws in call("list_workspaces")
assert call("set_workspace_access_mode", **wid, access_mode="auto_execute") is None
assert call("set_workspace_default_runner", **wid, runner_id=rid) is None
saved = next(w for w in call("list_workspaces") if w["id"] == ws["id"])
assert saved["access_mode"] == "auto_execute" and saved["default_runner"] == rid
extra = call("create_session", **wid, runner_id=rid, title="通过插件登记", external_session_id="external")
assert extra["external_session_id"] == "external"
assert extra in call("list_sessions")
update = call("update_session", session_id=extra["id"], title="更新", model="dynamic", thinking_level="high", unread=True)
assert update["unread"] and update["title"] == "更新"
assert update == call("get_session", session_id=extra["id"])
assert call("terminal_handoff_command", session_id=extra["id"])["command"].endswith("demo resume external")
assert call("delete_session", session_id=extra["id"])["ok"]
assert call("get_session", session_id=extra["id"]) is None
assert call("remove_workspace", **wid)["ok"]
assert ws["id"] not in [w["id"] for w in call("list_workspaces")]

info = call("detect_runners")[0]
assert info["id"] == rid and info["detected_models"] == ["dynamic"]
assert info["model_thinking_levels"]["dynamic"] == ["low","high"] and info["default_thinking_level"] == "high"
assert info in call("list_runners")
account = call("refresh_account", runner_id=rid)
assert account["runner_id"] == rid and account["message"] == "测试账号"
assert account in call("list_accounts")
assert call("set_permission_mode", mode="read_only")["mode"] == call("get_permission_mode") == "read_only"
assert call("session_usage", **sid) is None and call("all_session_usages") == {}

request = call("send_prompt", **sid, prompt="controls")["request_id"]
question = until(lambda: call("list_pending_questions").get(session["id"]))
assert question["request_id"] == request
assert call("submit_follow_up", **sid, prompt="change", mode="steer")["outcome"] == "steered"
until(lambda: any(e["kind"].get("text") == "change" for e in call("list_session_events", **sid)))
assert call("answer_question", **sid, question_id="q", answers=[dict(id="name",custom_text="Tether")])["ok"]
approval = until(lambda: call("list_pending_approvals").get(session["id"]))
assert approval["request_id"] == request
assert call("respond_approval", **sid, approval_id="a", option_id="yes")["ok"]
until(lambda: call("get_session", **sid)["status"] == "completed")
usage = call("session_usage", **sid)
assert usage["context"]["used_tokens"] == 25 and call("all_session_usages")[session["id"]] == usage
timeline = call("session_timeline", **sid)
assert timeline["session"]["id"] == session["id"] and timeline["events"] == call("list_session_events", **sid)
assert "已批准" in json.dumps(timeline["events"],ensure_ascii=False)

for cancel_method in ("cancel_request","cancel_session"):
    held = call("send_prompt", **sid, prompt="hold")["request_id"]
    for text in ("discard","resume"):
        queued = call("submit_follow_up", **sid, prompt=text, mode="queue")
        assert queued["outcome"] == "queued"
        assert call("list_queue", **sid)[-1]["id"] == queued["queued_id"]
        if text == "discard":
            assert call("remove_queued", **sid, queued_id=queued["queued_id"])["removed"]
    args = sid if cancel_method == "cancel_session" else dict(request_id=held)
    assert call(cancel_method, **args)["cancelled"]
    until(lambda: call("get_session", **sid)["status"] == "cancelled")
    assert call("resume_queue", **sid)["request_id"]
    until(lambda: call("get_session", **sid)["status"] == "completed")
    assert call("list_queue", **sid) == []
print(json.dumps(dict(event="app.log",params=dict(level="info",message="全部往返完成"))),flush=True)
for line in sys.stdin:
    if json.loads(line).get("event") == "host.shutdown":
        break
"#;

#[tokio::test]
async fn another_plugin_drives_local_sessions_through_the_full_core_and_runner_contract() {
    let root = tempfile::tempdir().unwrap();
    for (id, script, declarations) in [
        (
            "provider",
            RUNNER,
            "[[runners]]\nid='demo'\nsupports_account=true\nsupports_steer=true",
        ),
        ("client", CLIENT, ""),
    ] {
        let dir = root.path().join(id);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("main.py"), script).unwrap();
        fs::write(dir.join("plugin.toml"),format!("protocol_version=3\nid='{id}'\nname='{id}'\nversion='1'\nentry='python3 main.py'\n{declarations}")).unwrap();
    }
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let host = PluginHost::discover_in_with_settings(
        runtime.clone(),
        [
            root.path().to_owned(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins"),
        ],
        PluginSettingsStore::new(
            root.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
    );
    host.start_plugin("provider").await.unwrap();
    let ws = runtime
        .add_workspace(root.path(), AccessMode::ReadOnly)
        .unwrap();
    let session = runtime
        .create_session(
            &ws.id,
            "provider.demo",
            SessionOrigin::Local,
            "宿主会话",
            None,
            None,
        )
        .unwrap();
    let mut changes = host.subscribe();
    host.start_plugin("client").await.unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            changes.recv().await.unwrap();
            for plugin in host.list_plugins() {
                assert!(
                    !matches!(plugin.state, PluginState::Crashed { .. }),
                    "{:?}",
                    plugin.state
                );
                if plugin
                    .logs
                    .iter()
                    .any(|line| line.message == "全部往返完成")
                {
                    return;
                }
            }
        }
    })
    .await
    .unwrap();
    // 用量面板从真实 host.init 快照恢复刚刚通过 runner.turn_event 上报的用量和账号。
    host.push_app_state(tether_plugins::PluginAppState {
        active_session_id: Some(session.id),
        ..Default::default()
    });
    host.start_plugin("usage-panel").await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            changes.recv().await.unwrap();
            let snap = host.snapshot("usage-panel").unwrap();
            if let Some(tree) = snap.views.get(&tether_plugins::PluginSlot::RightPanel) {
                if snap
                    .status_items
                    .iter()
                    .any(|item| item.label == "上下文 25%")
                {
                    assert!(serde_json::to_string(tree).unwrap().contains("测试执行器"));
                    break;
                }
            }
        }
    })
    .await
    .unwrap();
    assert!(host.stop_all().await.is_empty());
}
