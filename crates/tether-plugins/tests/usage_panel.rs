use std::{collections::BTreeMap, path::Path, process::Stdio, time::Duration};

use serde_json::{json, Value};
use tether_core::{
    AccountLimit, AccountPlan, AccountState, ContextUsage, RunnerAccountInfo, RunnerInfo,
    SessionOrigin, SessionStatus, SessionUsage, TokenBreakdown,
};
use tether_plugins::{
    PluginAppState, PluginSessionSummary, PluginSlot, PluginSnapshotData, PluginTheme, RpcFrame,
    StatusItem, UiNode,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{ChildStdin, ChildStdout, Command},
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(5);

async fn send(input: &mut ChildStdin, frame: RpcFrame) {
    let mut data = serde_json::to_vec(&frame).unwrap();
    data.push(b'\n');
    input.write_all(&data).await.unwrap();
}

async fn read(output: &mut Lines<BufReader<ChildStdout>>) -> RpcFrame {
    let line = timeout(WAIT, output.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}：{line}"))
}

async fn views(output: &mut Lines<BufReader<ChildStdout>>) -> (Vec<StatusItem>, Value) {
    let RpcFrame::Event { event, params } = read(output).await else {
        panic!("缺少状态项事件")
    };
    assert_eq!(event, "ui.set_status_items");
    let items = serde_json::from_value(params["items"].clone()).unwrap();
    let RpcFrame::Event { event, params } = read(output).await else {
        panic!("缺少渲染事件")
    };
    assert_eq!(event, "ui.render");
    assert_eq!(params["slot"], json!(PluginSlot::Popover));
    let root: UiNode = serde_json::from_value(params["root"].clone()).unwrap();
    (items, serde_json::to_value(root).unwrap())
}

#[tokio::test]
async fn bundled_usage_panel_renders_reported_values_and_refreshes_the_active_runner() {
    let plugin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/usage-panel");
    let manifest: tether_plugins::PluginManifest =
        toml::from_str(&std::fs::read_to_string(plugin.join("plugin.toml")).unwrap()).unwrap();
    assert_eq!(manifest.slots, [PluginSlot::Popover]);
    assert_eq!(manifest.popover_size, tether_plugins::PopoverSize::Sm);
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
        RpcFrame::event(
            "host.init",
            json!({
                "protocol_version": tether_plugins::PROTOCOL_VERSION,
                "plugin_id": "usage-panel",
                "host_version": "0.1.0",
                "data_dir": "/tmp",
                "cache_dir": "/tmp",
                "app": PluginAppState {
                    theme: PluginTheme::Dark,
                    active_session_id: Some("session".into()),
                    ..Default::default()
                },
                "snapshot": PluginSnapshotData {
                    runners: vec![runner],
                    ..Default::default()
                },
                "settings": BTreeMap::<String, Value>::from([
                    ("show_footer".into(), json!(true)),
                    ("warn_context_percent".into(), json!(30)),
                ]),
            }),
        ),
    )
    .await;
    let (items, tree) = views(&mut output).await;
    assert!(items.is_empty());
    assert!(tree.to_string().contains("尚未获取"));
    assert!(!tree.to_string().contains("用量面板"));
    let cards = tree["children"].as_array().unwrap();
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0]["title"], "当前会话");
    assert_eq!(cards[1]["kind"], "card");
    let header = &cards[1]["children"][0];
    assert_eq!(header["kind"], "row");
    assert_eq!(header["justify"], "between");
    assert_eq!(header["children"][0]["value"], "执行器套餐与额度");
    let refresh = &header["children"][1];
    assert_eq!(refresh["label"], "刷新额度");
    assert_eq!(refresh["icon"], "refresh-cw");
    assert_eq!(refresh["icon_only"], true);

    send(
        &mut input,
        RpcFrame::event(
            "core.session_updated",
            json!({"session": PluginSessionSummary {
                id: "session".into(),
                title: "测试会话".into(),
                workspace_id: "workspace".into(),
                runner_id: "sample".into(),
                origin: SessionOrigin::Local,
                has_brain_prompt: false,
                external_session_id: None,
                status: SessionStatus::Running,
                model: None,
                thinking_level: None,
                service_tier: None,
                permission_mode: None,
                unread: false,
                created_at_ms: 0,
                updated_at_ms: 0,
                last_attention_at_ms: None,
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
            }}),
        ),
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
        tree["children"][0]["children"][0]["value_label"],
        "91.2k / 272k (34%)"
    );
    assert_eq!(
        tree["children"][0]["children"][2]["children"][0]["items"][3]["value"],
        "未提供"
    );

    send(
        &mut input,
        RpcFrame::event(
            "core.account_updated",
            json!({"account": RunnerAccountInfo {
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
            }}),
        ),
    )
    .await;
    let (items, tree) = views(&mut output).await;
    assert_eq!(items[2].label, "5 小时 42%");
    let account = &tree["children"][1]["children"][1]["children"];
    assert_eq!(account[0]["items"][0]["value"], "Pro");
    assert_eq!(account[1]["value"], 0.42);
    assert_eq!(account[2]["value"], "重置时间未提供");

    send(
        &mut input,
        RpcFrame::event(
            "settings.updated",
            json!({"settings":{"show_footer":false}}),
        ),
    )
    .await;
    assert!(views(&mut output).await.0.is_empty());
    send(
        &mut input,
        RpcFrame::event(
            "ui.action",
            json!({"action_id":"refresh_accounts","source":"slot","slot":"popover","payload":null}),
        ),
    )
    .await;
    for (name, expected) in [
        ("core.refresh_account", json!({"runner_id":"sample"})),
        (
            "app.toast",
            json!({"message":"已请求刷新额度","tone":"info"}),
        ),
    ] {
        let RpcFrame::Event { event, params } = read(&mut output).await else {
            panic!("缺少刷新事件")
        };
        assert_eq!((event.as_str(), params), (name, expected));
    }
    send(&mut input, RpcFrame::event("host.shutdown", json!({}))).await;
    assert!(timeout(WAIT, child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
}

#[tokio::test]
async fn bundled_usage_panel_normalizes_legacy_uncached_input_tokens() {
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
    send(
        &mut input,
        RpcFrame::event(
            "host.init",
            json!({
                "protocol_version": tether_plugins::PROTOCOL_VERSION,
                "plugin_id": "usage-panel",
                "host_version": "0.1.0",
                "data_dir": "/tmp",
                "cache_dir": "/tmp",
                "app": PluginAppState {
                    theme: PluginTheme::Dark,
                    active_session_id: Some("session".into()),
                    ..Default::default()
                },
                "snapshot": PluginSnapshotData::default(),
                "settings": BTreeMap::<String, Value>::from([("show_footer".into(), json!(true))]),
            }),
        ),
    )
    .await;
    let _ = views(&mut output).await;

    // 历史落盘的旧口径：cached_input_tokens > input_tokens（原会错误算出 1757%）。
    send(
        &mut input,
        RpcFrame::event(
            "core.session_updated",
            json!({"session": PluginSessionSummary {
                id: "session".into(),
                title: "旧会话".into(),
                workspace_id: "workspace".into(),
                runner_id: "agy".into(),
                origin: SessionOrigin::Local,
                has_brain_prompt: false,
                external_session_id: None,
                status: SessionStatus::Idle,
                model: None,
                thinking_level: None,
                service_tier: None,
                permission_mode: None,
                unread: false,
                created_at_ms: 0,
                updated_at_ms: 0,
                last_attention_at_ms: None,
                usage: Some(SessionUsage {
                    last_turn: Some(TokenBreakdown {
                        input_tokens: Some(50_200),
                        cached_input_tokens: Some(882_000),
                        output_tokens: Some(8_200),
                        total_tokens: Some(940_400),
                        ..Default::default()
                    }),
                    session_total: Some(TokenBreakdown {
                        input_tokens: Some(216_892),
                        cached_input_tokens: Some(2_360_262),
                        output_tokens: Some(28_383),
                        reasoning_tokens: Some(12_921),
                        total_tokens: Some(2_605_537),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            }}),
        ),
    )
    .await;
    let (items, tree) = views(&mut output).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "缓存 95%");
    assert_eq!(
        items[0].tooltip.as_deref(),
        Some("本轮缓存命中 882,000 / 932,200")
    );
    assert_eq!(
        tree["children"][0]["children"][1]["children"][0]["value"],
        "95"
    );
    assert_eq!(
        tree["children"][0]["children"][1]["children"][1]["value"],
        "932.2k / 8.2k"
    );
    assert_eq!(
        tree["children"][0]["children"][2]["children"][0]["items"][0]["value"],
        "2,577,154"
    );

    // 历史低命中率旧口径：cached <= input，但 input + cached + output == total。
    send(
        &mut input,
        RpcFrame::event(
            "core.session_updated",
            json!({"session": PluginSessionSummary {
                id: "session".into(),
                title: "低命中率旧会话".into(),
                workspace_id: "workspace".into(),
                runner_id: "agy".into(),
                origin: SessionOrigin::Local,
                has_brain_prompt: false,
                external_session_id: None,
                status: SessionStatus::Idle,
                model: None,
                thinking_level: None,
                service_tier: None,
                permission_mode: None,
                unread: false,
                created_at_ms: 0,
                updated_at_ms: 0,
                last_attention_at_ms: None,
                usage: Some(SessionUsage {
                    last_turn: Some(TokenBreakdown {
                        input_tokens: Some(60_000),
                        cached_input_tokens: Some(40_000),
                        output_tokens: Some(5_000),
                        total_tokens: Some(105_000),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            }}),
        ),
    )
    .await;
    let (items, tree) = views(&mut output).await;
    assert_eq!(items[0].label, "缓存 40%");
    assert_eq!(
        tree["children"][0]["children"][1]["children"][1]["value"],
        "100k / 5k"
    );

    send(&mut input, RpcFrame::event("host.shutdown", json!({}))).await;
    assert!(timeout(WAIT, child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
}

#[tokio::test]
async fn bundled_usage_panel_displays_grouped_limits_omits_missing_plan_and_tracks_active_model() {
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
        "id": "agy", "display_name": "Antigravity", "available": true, "detected_models": []
    }))
    .unwrap();
    let make_session = |model: &str| PluginSessionSummary {
        id: "session".into(),
        title: "多分组会话".into(),
        workspace_id: "workspace".into(),
        runner_id: "agy".into(),
        origin: SessionOrigin::Local,
        has_brain_prompt: false,
        external_session_id: None,
        status: SessionStatus::Idle,
        model: Some(model.into()),
        thinking_level: None,
        service_tier: None,
        permission_mode: None,
        unread: false,
        created_at_ms: 0,
        updated_at_ms: 0,
        last_attention_at_ms: None,
        usage: None,
    };
    send(
        &mut input,
        RpcFrame::event(
            "host.init",
            json!({
                "protocol_version": tether_plugins::PROTOCOL_VERSION,
                "plugin_id": "usage-panel",
                "host_version": "0.1.0",
                "data_dir": "/tmp",
                "cache_dir": "/tmp",
                "app": PluginAppState {
                    theme: PluginTheme::Dark,
                    active_session_id: Some("session".into()),
                    ..Default::default()
                },
                "snapshot": PluginSnapshotData {
                    runners: vec![runner],
                    sessions: vec![make_session("gemini-4-neon")],
                    accounts: vec![RunnerAccountInfo {
                        runner_id: "agy".into(),
                        state: AccountState::Ok,
                        plan: None,
                        limits: vec![
                            AccountLimit {
                                id: "gemini-5h".into(),
                                label: "Gemini · 5 小时".into(),
                                used_percent: Some(5.2),
                                used: None,
                                limit: None,
                                unit: None,
                                window_minutes: Some(300),
                                resets_at_ms: Some(4_102_444_800_000),
                                reached: false,
                            },
                            AccountLimit {
                                id: "gemini-weekly".into(),
                                label: "Gemini · 7 天".into(),
                                used_percent: Some(15.0),
                                used: None,
                                limit: None,
                                unit: None,
                                window_minutes: Some(10_080),
                                resets_at_ms: Some(4_102_444_800_000),
                                reached: false,
                            },
                            AccountLimit {
                                id: "3p-5h".into(),
                                label: "Claude / GPT · 5 小时".into(),
                                used_percent: Some(0.0),
                                used: None,
                                limit: None,
                                unit: None,
                                window_minutes: Some(300),
                                resets_at_ms: None,
                                reached: false,
                            },
                        ],
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                "settings": BTreeMap::<String, Value>::from([("show_footer".into(), json!(true))]),
            }),
        ),
    )
    .await;
    let (items, tree) = views(&mut output).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "Gemini · 5 小时 5%");
    assert_eq!(
        items[0].tooltip.as_deref(),
        Some("Gemini · 5 小时 5% · Gemini · 7 天 15% · Claude / GPT · 5 小时 0%")
    );
    let account = &tree["children"][1]["children"][1]["children"];
    // 无套餐名时不渲染多余的「套餐: 未提供」行，直接展示各分组进度条。
    assert_eq!(account[0]["kind"], "progress");
    assert_eq!(account[0]["label"], "Gemini · 5 小时");
    assert_eq!(account[2]["label"], "Gemini · 7 天");
    assert_eq!(account[4]["label"], "Claude / GPT · 5 小时");
    assert_eq!(account[5]["value"], "尚未使用（未开始计时）");

    send(
        &mut input,
        RpcFrame::event(
            "core.session_updated",
            json!({"session": make_session("claude-opus-5-5")}),
        ),
    )
    .await;
    let (items, _) = views(&mut output).await;
    assert_eq!(items[0].label, "Claude / GPT · 5 小时 0%");

    send(&mut input, RpcFrame::event("host.shutdown", json!({}))).await;
    assert!(timeout(WAIT, child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
}
