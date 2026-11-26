use std::{collections::BTreeMap, path::Path, process::Stdio, time::Duration};

use serde_json::{json, Value};
use tether_core::{
    AccountLimit, AccountPlan, AccountState, ContextUsage, RunnerAccountInfo, RunnerInfo,
    SessionOrigin, SessionStatus, SessionUsage, TokenBreakdown,
};
use tether_plugins::{
    HostToPlugin, PluginAppState, PluginSessionSummary, PluginSlot, PluginSnapshotData,
    PluginTheme, PluginToHost, PluginUiEffect, RefreshTarget, StatusItem,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{ChildStdin, ChildStdout, Command},
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(5);

async fn send(input: &mut ChildStdin, frame: HostToPlugin) {
    let mut data = serde_json::to_vec(&frame).unwrap();
    data.push(b'\n');
    input.write_all(&data).await.unwrap();
}

async fn read(output: &mut Lines<BufReader<ChildStdout>>) -> PluginToHost {
    let line = timeout(WAIT, output.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}：{line}"))
}

async fn views(output: &mut Lines<BufReader<ChildStdout>>) -> (Vec<StatusItem>, Value) {
    let PluginToHost::SetStatusItems { items } = read(output).await else {
        panic!("缺少状态项帧")
    };
    let mut views = Vec::new();
    for expected in [PluginSlot::Popover, PluginSlot::RightPanel] {
        let PluginToHost::Render { slot, root } = read(output).await else {
            panic!("缺少视图帧")
        };
        assert_eq!(slot, expected);
        views.push(root);
    }
    assert_eq!(views[0], views[1]);
    (items, serde_json::to_value(&views[0]).unwrap())
}

#[tokio::test]
async fn bundled_usage_panel_renders_reported_values_and_refreshes_the_active_runner() {
    let plugin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/usage-panel");
    let mut child = Command::new("python3")
        .arg("main.py")
        .current_dir(plugin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let runner: RunnerInfo = serde_json::from_value(json!({
        "id": "sample", "display_name": "测试执行器", "available": true, "detected_models": []
    }))
    .unwrap();
    send(
        &mut input,
        HostToPlugin::Init {
            protocol_version: 1,
            plugin_id: "usage-panel".into(),
            host_version: "0.1.0".into(),
            data_dir: "/tmp".into(),
            cache_dir: "/tmp".into(),
            app: PluginAppState {
                theme: PluginTheme::Dark,
                active_session_id: Some("session".into()),
            },
            snapshot: PluginSnapshotData {
                runners: Some(vec![runner]),
                ..Default::default()
            },
            settings: BTreeMap::from([
                ("show_footer".into(), json!(true)),
                ("warn_context_percent".into(), json!(30)),
            ]),
        },
    )
    .await;
    let (items, tree) = views(&mut output).await;
    assert!(items.is_empty());
    assert!(tree.to_string().contains("尚未获取"));

    send(
        &mut input,
        HostToPlugin::SessionUpdated {
            session: PluginSessionSummary {
                id: "session".into(),
                title: "测试会话".into(),
                workspace_id: "workspace".into(),
                runner_id: "sample".into(),
                origin: SessionOrigin::Local,
                has_brain_prompt: false,
                status: SessionStatus::Running,
                model: None,
                thinking_level: None,
                unread: false,
                created_at_ms: 0,
                updated_at_ms: 0,
                usage: Some(SessionUsage {
                    context: Some(ContextUsage {
                        used_tokens: 91_200,
                        window_tokens: Some(272_000),
                    }),
                    last_turn: Some(TokenBreakdown {
                        input_tokens: Some(10_000),
                        cached_input_tokens: Some(6_000),
                        output_tokens: Some(1_800),
                        ..Default::default()
                    }),
                    session_total: Some(TokenBreakdown {
                        input_tokens: Some(124_000),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            },
        },
    )
    .await;
    let (items, tree) = views(&mut output).await;
    assert_eq!(
        items
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        ["上下文 34%", "缓存 60%"]
    );
    assert_eq!(items[0].tone.as_deref(), Some("warning"));
    assert_eq!(items[1].tone.as_deref(), Some("success"));
    assert!(items
        .iter()
        .all(|item| item.action_id.as_deref() == Some("usage_summary")));
    assert_eq!(
        tree["children"][1]["children"][0]["value_label"],
        "91.2k / 272k (34%)"
    );
    assert_eq!(
        tree["children"][1]["children"][2]["children"][0]["items"][3]["value"],
        "未提供"
    );

    send(
        &mut input,
        HostToPlugin::AccountUpdated {
            account: RunnerAccountInfo {
                runner_id: "sample".into(),
                state: AccountState::Ok,
                plan: Some(AccountPlan {
                    id: "pro".into(),
                    label: "Pro".into(),
                }),
                limits: vec![AccountLimit {
                    id: "primary".into(),
                    label: "主要额度".into(),
                    used_percent: Some(42.),
                    used: None,
                    limit: None,
                    unit: None,
                    window_minutes: Some(300),
                    resets_at_ms: None,
                    reached: false,
                }],
                ..Default::default()
            },
        },
    )
    .await;
    let (items, tree) = views(&mut output).await;
    assert_eq!(items[2].label, "5 小时 42%");
    let account = &tree["children"][2]["children"][0]["children"];
    assert_eq!(account[0]["items"][0]["value"], "Pro");
    assert_eq!(account[1]["value"], 0.42);
    assert_eq!(account[2]["value"], "重置时间未提供");

    send(
        &mut input,
        HostToPlugin::SettingsUpdated {
            settings: BTreeMap::from([("show_footer".into(), json!(false))]),
        },
    )
    .await;
    assert!(views(&mut output).await.0.is_empty());
    send(
        &mut input,
        HostToPlugin::Action {
            action_id: "refresh_accounts".into(),
            payload: Value::Null,
            source: "slot".into(),
            slot: Some(PluginSlot::Popover),
        },
    )
    .await;
    assert!(matches!(read(&mut output).await, PluginToHost::Refresh {
        target: RefreshTarget::Account { runner_id }
    } if runner_id == "sample"));
    assert!(matches!(read(&mut output).await, PluginToHost::UiEffect {
        effect: PluginUiEffect::Toast { message, .. }
    } if message == "已请求刷新额度"));

    send(&mut input, HostToPlugin::Shutdown).await;
    assert!(timeout(WAIT, child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
}
