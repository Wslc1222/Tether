use std::{fs, sync::Arc, time::Duration};
use tether_core::{AccessMode, SessionOrigin, SqliteStore, TetherRuntime};
use tether_plugins::{
    settings::{MemorySecretStore, PluginSettingsStore},
    ui::ChartData,
    PluginHost, PluginState, UiNode,
};

// 执行器只处理宿主交付的工作。第二个插件通过 core.* 操作由宿主创建的会话。
const RUNNER: &str = r#"
import json, sys

def send(**frame):
    print(json.dumps(frame), flush=True)

def turn(ids, event_type, **fields):
    send(event="runner.turn_event", params=dict(**ids, event=dict(type=event_type, **fields)))

for line in sys.stdin:
    frame = json.loads(line)
    method = frame.get("event") or frame["method"]
    p = frame["params"]
    if method == "host.shutdown":
        break
    if method == "runner.detect":
        send(id=frame["id"], ok=True, result=dict(id="local", display_name="测试执行器", available=True,
             detected_models=["dynamic"], default_model="dynamic", default_thinking_level="high",
             model_display_names={"dynamic":"动态模型"}, model_default_service_tiers={"dynamic":"default"},
             model_service_tiers={"dynamic":[dict(id="default",label="标准"),dict(id="priority",label="Fast")]},
             model_thinking_levels={"dynamic":["low","high"]}, supports_steer=True, supports_images=True,
             commands=[dict(name="diagnose", description="诊断", source="探测")]))
    elif method == "runner.list_commands":
        assert p["runner_id"] == "provider.demo" and p["workspace_path"].startswith("/")
        if "external_session_id" in p:
            assert p["external_session_id"] == "external"
        send(id=frame["id"], ok=True, result=[
            dict(name="inspect", description="检查", source="工作区", kind="skill")])
    elif method == "runner.probe_account":
        send(id=frame["id"], ok=True, result=dict(runner_id="local", state="ok", message="测试账号",
             limits=[dict(id="day",label="每日",used_percent=80,reached=False)]))
    elif method == "runner.terminal_handoff":
        send(id=frame["id"], ok=True, result={"command":"demo resume " + p["external_session_id"]})
    elif method == "runner.run_turn":
        req = p["request"]
        ids = dict(runner_id=p["runner_id"], session_id=req["session_id"], request_id=req["request_id"])
        if req["prompt"].startswith("提炼标题"):
            assert req["permission_mode"] == "read_only" and not req["external_session_id"]
            assert req["model"] == "dynamic" and req["thinking_level"] == "low" and req["service_tier"] == "priority"
            assert "assistant: 已定位" in req["prompt"] and "user: 修复问题" in req["prompt"]
            # 生成尚未结束，宿主仍须能处理执行器插件发出的内核请求。
            send(id="config", method="core.get_title_generation_config", params={})
            reply = json.loads(sys.stdin.readline())
            assert reply["id"] == "config" and reply["result"]["enabled"] is False, reply
            turn(ids, "completed", summary="标题：修复问题并回归")
        elif req["prompt"] == "controls":
            assert req["thinking_level"] == "high"
            assert req["service_tier"] == "priority"
            turn(ids, "resolved_options", thinking_level=req["thinking_level"], service_tier="priority")
            turn(ids, "usage_updated", usage=dict(context=dict(used_tokens=25,window_tokens=100),updated_at_ms=1))
            turn(ids, "plan", entries=[dict(content="检查",status="pending")])
            for status in ("pending", "in_progress", "in_progress", "completed"):
                turn(ids, "tool_call", tool_name="sh", summary="验证", call_id="one", kind="execute",
                     status=status, content=[dict(type="terminal", output="头"+"字"*12000+"尾")])
            turn(ids, "plan", entries=[])
            turn(ids, "question_requested", question=dict(question_id="q", questions=[
                dict(id="name", prompt="名称？", allow_custom=True)]))
        elif req["prompt"] in ("resume", "resume standard"):
            assert req["thinking_level"] == ("high" if req["prompt"] == "resume" else None)
            assert req["service_tier"] == "default"
            turn(ids, "completed", summary="已恢复")
        elif req["prompt"] == "请 /inspect --base main":
            assert req["slash_command"] == dict(name="inspect", arguments="--base main", prefix="请")
            assert req["thinking_level"] is None
            assert req["service_tier"] is None
            turn(ids, "resolved_options", service_tier="priority")
            turn(ids, "completed", summary="已调用原生命令")
        elif req["prompt"] in ("/inspect", "查看 /home/user/path"):
            assert "slash_command" not in req
            assert req["service_tier"] == "priority"
            turn(ids, "completed", summary="按正文发送")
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
fallback = next(r for r in init["snapshot"]["runners"] if r["id"] == rid)
assert fallback["model_display_names"] == {"fallback":"清单模型"}
assert fallback["default_service_tier"] == "default"
assert fallback["service_tiers"] == [dict(id="default",label="标准")]
session = init["snapshot"]["sessions"][0]
sid = dict(session_id=session["id"])
ws = call("add_workspace", path=str(Path.cwd()))
wid = dict(workspace_id=ws["id"])
assert ws in call("list_workspaces")
assert call("set_workspace_access_mode", **wid, access_mode="auto_execute") is None
assert call("set_workspace_default_runner", **wid, runner_id=rid) is None
saved = next(w for w in call("list_workspaces") if w["id"] == ws["id"])
assert saved["access_mode"] == "auto_execute" and saved["default_runner"] == rid
extra = call("create_session", **wid, runner_id=rid, title="通过插件登记", external_session_id="external", service_tier="priority")
assert extra["external_session_id"] == "external" and extra["service_tier"] == "priority"
assert extra in call("list_sessions")
update = call("update_session", session_id=extra["id"], title="更新", model="dynamic", thinking_level="high", unread=True)
assert update["unread"] and update["title"] == "更新"
assert update == call("get_session", session_id=extra["id"])
renamed = call("update_session", session_id=extra["id"], title="改名")
assert renamed["thinking_level"] == "high" and renamed["service_tier"] == "priority"
assert call("update_session", session_id=extra["id"], service_tier=" ")["service_tier"] is None
assert call("update_session", session_id=extra["id"], service_tier=" default ")["service_tier"] == "default"
assert call("update_session", session_id=extra["id"], service_tier=None)["service_tier"] is None
assert call("update_session", session_id=extra["id"], thinking_level=None)["thinking_level"] is None
assert call("terminal_handoff_command", session_id=extra["id"])["command"].endswith("demo resume external")
assert call("delete_session", session_id=extra["id"])["ok"]
assert call("get_session", session_id=extra["id"]) is None
assert call("remove_workspace", **wid)["ok"]
assert ws["id"] not in [w["id"] for w in call("list_workspaces")]

info = call("detect_runners")[0]
assert info["id"] == rid and info["detected_models"] == ["dynamic"]
assert info["model_thinking_levels"]["dynamic"] == ["low","high"] and info["default_thinking_level"] == "high"
assert info["model_display_names"]["dynamic"] == "动态模型"
assert [tier["id"] for tier in info["model_service_tiers"]["dynamic"]] == ["default","priority"]
assert info["model_default_service_tiers"]["dynamic"] == "default"
assert info in call("list_runners")
commands = call("list_runner_commands", **sid, workspace_id=session["workspace_id"], runner_id=rid)
assert [(item["name"], item["source"], item["kind"]) for item in commands] == [
    ("baseline", "清单", "command"), ("diagnose", "探测", "command"), ("inspect", "工作区", "skill")]
account = call("refresh_account", runner_id=rid)
assert account["runner_id"] == rid and account["message"] == "测试账号"
assert account in call("list_accounts")
assert call("set_permission_mode", mode="read_only")["mode"] == call("get_permission_mode") == "read_only"
config = dict(enabled=False,runner_id=rid,model="dynamic",thinking_level="high",service_tier="priority")
assert call("set_title_generation_config", **config) == call("get_title_generation_config") == config
generated = call("generate_session_title", **sid, messages=[dict(role="assistant",text="已定位")],
                 text="修复问题", prompt="提炼标题", max_chars=4, thinking_level="low")
assert generated == dict(title="修复问题", applied=False, runner_id=rid, model="dynamic"), generated
assert call("get_session", **sid)["title"] == session["title"]
assert call("session_usage", **sid) is None and call("all_session_usages") == {}

shared = Path("shared.png").resolve()
shared.write_bytes(b"borrowed")
pictures = [dict(path=str(shared),mime_type="image/png"),dict(media_type="image/png",data_base64="aW5saW5l",path=str(shared))]
request = call("send_prompt", **sid, prompt="controls",images=pictures, thinking_level=" high ", service_tier=" priority ")["request_id"]
question = until(lambda: call("list_pending_questions").get(session["id"]))
assert question["request_id"] == request
active_session = call("get_session", **sid)
assert active_session["thinking_level"] is None and active_session["service_tier"] is None
assert call("submit_follow_up", **sid, prompt="change", images=pictures, mode="steer")["outcome"] == "steered"
until(lambda: any(e["kind"].get("text") == "change" for e in call("list_session_events", **sid)))
owned = []
for event in call("list_session_events", **sid):
    if event["kind"].get("text") in ("controls","change"):
        borrowed, inline = event["kind"]["images"]
        assert borrowed["path"] == str(shared)
        file = Path(inline["path"])
        assert file.parent.name == sid["session_id"] and file.read_bytes() == b"inline"
        owned.append(file)
assert len(set(owned)) == 2
assert call("answer_question", **sid, question_id="q", answers=[dict(id="name",custom_text="Tether")])["ok"]
approval = until(lambda: call("list_pending_approvals").get(session["id"]))
assert approval["request_id"] == request
assert call("submit_follow_up", **sid, prompt="请 /inspect --base main", mode="steer")["outcome"] == "queued"
assert call("respond_approval", **sid, approval_id="a", option_id="yes")["ok"]
until(lambda: any(e["kind"].get("summary") == "已调用原生命令" for e in call("list_session_events", **sid)))
assert call("get_session", **sid)["service_tier"] == "priority"
usage = call("session_usage", **sid)
assert usage["context"]["used_tokens"] == 25 and call("all_session_usages")[session["id"]] == usage
timeline = call("session_timeline", **sid)
assert timeline["session"]["id"] == session["id"] and timeline["events"] == call("list_session_events", **sid)
assert "已批准" in json.dumps(timeline["events"],ensure_ascii=False)
kinds = [e["kind"] for e in timeline["events"]]
assert [len(k["entries"]) for k in kinds if k["type"] == "plan"] == [1,0]
tools = [k for k in kinds if k["type"] == "tool_call"]
assert [k["status"] for k in tools] == ["pending", "in_progress", "completed"]
assert tools[-1]["ok"] and tools[-1]["content"][0]["truncated"]
assert len(tools[-1]["content"][0]["output"].encode()) <= 32768

for cancel_method, follow_up_mode in (("cancel_request", "queue"), ("cancel_session", "steer")):
    held = call("send_prompt", **sid, prompt="hold")["request_id"]
    discarded = call("submit_follow_up", **sid, prompt="discard", mode="queue")["queued_id"]
    assert "thinking_level" not in call("list_queue", **sid)[-1]
    assert call("remove_queued", **sid, queued_id=discarded)["removed"]
    text, level = ("resume", " high ") if follow_up_mode == "queue" else ("resume standard", None)
    queued = call("submit_follow_up", **sid, prompt=text, mode=follow_up_mode, thinking_level=level, service_tier=" default ")
    assert queued["outcome"] == "queued"
    item, = call("list_queue", **sid)
    assert item["id"] == queued["queued_id"] and item["service_tier"] == "default"
    args = sid if cancel_method == "cancel_session" else dict(request_id=held)
    assert call(cancel_method, **args)["cancelled"]
    until(lambda: call("get_session", **sid)["status"] == "cancelled")
    assert call("resume_queue", **sid)["request_id"]
    until(lambda: call("get_session", **sid)["status"] == "completed")
    assert call("list_queue", **sid) == []
for text in ("/inspect", "查看 /home/user/path"):
    request = call("send_prompt", **sid, prompt=text)["request_id"]
    until(lambda: any(e["request_id"] == request and e["kind"].get("summary") == "按正文发送" for e in call("list_session_events", **sid)))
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
            "[[runners]]\nid='demo'\nsupports_account=true\nsupports_steer=true\nsupports_images=true\nsupports_commands=true\ncommands=[{name='baseline',description='静态指令',source='清单'}]\nmodels=['fallback']\nmodel_display_names={fallback='清单模型'}\ndefault_service_tier='default'\nservice_tiers=[{id='default',label='标准'}]",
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
    host.set_slot_visible("usage-panel", tether_plugins::PluginSlot::Popover, true)
        .unwrap();
    host.dispatch_action_from(
        "usage-panel",
        "set_page",
        serde_json::json!({"value":"context"}),
        "slot",
        Some(tether_plugins::PluginSlot::Popover),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            changes.recv().await.unwrap();
            let snap = host.snapshot("usage-panel").unwrap();
            if let Some(tree) = snap.views.get(&tether_plugins::PluginSlot::Popover) {
                if snap
                    .status_items
                    .iter()
                    .any(|item| item.label == "上下文 25%" && item.active)
                {
                    let mut ring = false;
                    let mut stat = false;
                    tree.visit(&mut |node| match node {
                        UiNode::Chart(chart) if chart.key.as_deref() == Some("ctx-ring") => {
                            ring = matches!(&chart.data, ChartData::Ring { value, value_label: Some(label), .. }
                                if value.0 == 0.25 && label == "25%");
                        }
                        UiNode::Stat { label, value, .. } if label == "已用 / 窗口总量" => {
                            stat = value == "25 / 100";
                        }
                        _ => {}
                    });
                    assert!(ring && stat);
                    break;
                }
            }
        }
    })
    .await
    .unwrap();
    host.dispatch_action_from(
        "usage-panel",
        "open_panel",
        serde_json::json!({"panel": "quota"}),
        "status_item",
        None,
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snap = host.snapshot("usage-panel").unwrap();
            if let Some(tree) = snap.views.get(&tether_plugins::PluginSlot::Popover) {
                let mut quota_page = false;
                let mut runner_heading = false;
                let mut remaining_bar = false;
                tree.visit(&mut |node| match node {
                    UiNode::Segmented {
                        selected: Some(page),
                        action_id,
                        ..
                    } if page == "quota" && action_id == "set_page" => quota_page = true,
                    UiNode::Text { value, .. } if value == "测试执行器" => {
                        runner_heading = true
                    }
                    UiNode::Chart(chart) => {
                        if let ChartData::Meter { items } = &chart.data {
                            remaining_bar |= items.iter().any(|item| {
                                item.value_label.as_deref() == Some("20%") && item.value.0 == 0.2
                            });
                        }
                    }
                    _ => {}
                });
                if quota_page {
                    assert!(runner_heading && remaining_bar);
                    assert!(snap.status_items.iter().any(|item| item.label == "额度 20%"
                        && item.active
                        && item
                            .tooltip
                            .as_deref()
                            .is_some_and(|text| text.contains("每日"))
                        && item.tone.as_deref() == Some("warning")));
                    break;
                }
            }
            changes.recv().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(host.stop_all().await.is_empty());
}
