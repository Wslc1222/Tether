use std::{path::Path, process::Stdio, time::Duration};

use serde_json::{json, Value};
use tether_plugins::{PluginManifest, PluginSlot, PopoverSize, RpcFrame, StatusItem, UiNode};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(5);

struct Panel {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
}

impl Panel {
    async fn start(sessions: Value, runners: Value, accounts: Value) -> Self {
        let mut child = Command::new("python3")
            .arg("main.py")
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/usage-panel"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut panel = Self {
            child,
            input,
            output,
        };
        panel
            .send(
                "host.init",
                json!({
                    "protocol_version": 3,
                    "app": {"active_session_id": "session"},
                    "settings": {"warn_context_percent": 30},
                    "snapshot": {"sessions": sessions, "runners": runners, "accounts": accounts},
                }),
            )
            .await;
        panel
    }

    async fn send(&mut self, event: &str, params: Value) {
        let mut bytes = serde_json::to_vec(&RpcFrame::event(event, params)).unwrap();
        bytes.push(b'\n');
        self.input.write_all(&bytes).await.unwrap();
    }

    async fn receive(&mut self, expected: &str) -> Value {
        let line = timeout(WAIT, self.output.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let frame = serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}: {line}"));
        let RpcFrame::Event { event, params } = frame else {
            panic!("需要 {expected} 事件，收到 {frame:?}");
        };
        assert_eq!(event, expected);
        params
    }

    async fn view(&mut self, title: &str) -> (Vec<StatusItem>, Value) {
        let items = self.items().await;
        (items, self.root(title).await)
    }

    async fn items(&mut self) -> Vec<StatusItem> {
        let params = self.receive("ui.set_status_items").await;
        serde_json::from_value(params["items"].clone()).unwrap()
    }

    async fn root(&mut self, title: &str) -> Value {
        let params = self.receive("ui.render").await;
        assert_eq!(params["slot"], json!(PluginSlot::Popover));
        let root: UiNode = serde_json::from_value(params["root"].clone()).unwrap();
        let root = serde_json::to_value(root).unwrap();
        let header = &root["children"][0];
        assert_eq!(header["direction"], "row");
        let heading = &header["children"][1]["children"][0];
        assert_eq!(heading["align"], "center");
        assert_eq!(heading["value"], title);
        let buttons = nodes(header, "button");
        for (button, action, label) in [
            (buttons.first().unwrap(), "page_prev", "‹"),
            (buttons.last().unwrap(), "page_next", "›"),
        ] {
            assert_eq!(button["action_id"], action);
            assert_eq!(button["label"], label);
            assert_eq!(button["tone"], "ghost");
            assert_eq!(button["size"], "xs");
        }
        assert!(nodes(&root, "scroll").is_empty());
        root
    }

    async fn action(&mut self, id: &str, target: Option<&str>) {
        let (source, slot, payload) = match target {
            Some(panel) => ("status_item", Value::Null, json!({"panel": panel})),
            None => ("slot", json!("popover"), Value::Null),
        };
        self.send(
            "ui.action",
            json!({
                "action_id": id, "source": source, "slot": slot, "payload": payload,
            }),
        )
        .await;
    }

    async fn popover(&mut self, open: bool) {
        assert_eq!(
            self.receive("ui.set_popover").await,
            json!({
                "open": open, "action_id": "usage_summary",
            })
        );
    }

    async fn visibility(&mut self, visible: bool) {
        self.send(
            "ui.slot_state",
            json!({"slot": "popover", "visible": visible}),
        )
        .await;
    }

    async fn finish(mut self) {
        self.send("host.shutdown", json!({})).await;
        assert!(timeout(WAIT, self.child.wait())
            .await
            .unwrap()
            .unwrap()
            .success());
    }
}

fn nodes<'a>(root: &'a Value, kind: &str) -> Vec<&'a Value> {
    let mut matches = Vec::new();
    if root["kind"] == kind {
        matches.push(root);
    }
    if let Some(children) = root["children"].as_array() {
        for child in children {
            matches.extend(nodes(child, kind));
        }
    }
    matches
}

fn row<'a>(root: &'a Value, label: &str) -> &'a Value {
    nodes(root, "key_value")
        .into_iter()
        .flat_map(|table| table["items"].as_array().unwrap())
        .find(|item| item["key"] == label)
        .map_or(&Value::Null, |item| &item["value"])
}

#[tokio::test]
async fn capsules_open_switch_and_close_paginated_popover() {
    let manifest: PluginManifest =
        toml::from_str(include_str!("../../../plugins/usage-panel/plugin.toml")).unwrap();
    assert_eq!(manifest.slots, [PluginSlot::Popover]);
    assert_eq!(manifest.popover_size, PopoverSize::Md);
    assert_eq!(manifest.entries.header_actions.len(), 1);
    assert_eq!(manifest.entries.header_actions[0].id, "usage_summary");
    let setting = manifest
        .settings
        .iter()
        .find(|field| field.key == "show_perf_capsule")
        .unwrap();
    assert_eq!(setting.default, Some(json!(true)));
    assert_eq!(setting.label, "在底栏显示性能胶囊");
    assert_eq!(serde_json::to_value(setting.kind).unwrap(), "boolean");

    let mut panel = Panel::start(
        json!([{"id": "session", "runner_id": "sample", "usage": {
            "context": {"used_tokens": 91200, "window_tokens": 272000},
            "last_turn": {"input_tokens": 100, "cached_input_tokens": 60},
            "last_turn_metrics": {"ttft_ms": 900, "output_tps": 48.2},
        }}]),
        json!([{"id": "sample", "display_name": "测试执行器"}]),
        json!([{"runner_id": "sample", "state": "ok", "limits": [
            {"label": "主要额度", "window_minutes": 300, "used_percent": 42}
        ]}]),
    )
    .await;
    panel.visibility(true).await;
    let (items, root) = panel.view("上下文 · 1/4").await;
    assert_eq!(
        nodes(&root, "progress")[0]["value_label"],
        "91.2k / 272k (34%)"
    );
    assert_eq!(nodes(&root, "stat")[0]["value"], "180.8k");
    assert_eq!(items.len(), 4);
    assert_eq!(items[0].tone.as_deref(), Some("warning"));
    assert_eq!(items[1].tone.as_deref(), Some("success"));
    for (item, (id, label, icon, target)) in items.iter().zip([
        ("context", "上下文 34%", "gauge", "context"),
        ("cache", "缓存 60%", "layers", "cache"),
        ("perf", "48 tok/s · 0.9s", "sparkles", "perf"),
        ("account", "5 小时 42%", "clock", "quota"),
    ]) {
        assert_eq!(item.id, id);
        assert_eq!(item.label, label);
        assert_eq!(item.icon.as_deref(), Some(icon));
        assert!(item.popover_trigger);
        assert_eq!(item.action_id.as_deref(), Some("open_panel"));
        assert_eq!(item.payload, Some(json!({"panel": target})));
    }

    panel.action("open_panel", Some("cache")).await;
    panel.root("缓存 · 2/4").await;
    panel.popover(true).await;
    panel.action("open_panel", Some("perf")).await;
    panel.root("性能 · 3/4").await;
    panel.popover(true).await;
    panel.action("open_panel", Some("perf")).await;
    panel.popover(false).await;
    panel.visibility(false).await;
    panel.action("open_panel", Some("perf")).await;
    panel.popover(true).await;
    panel.visibility(true).await;
    panel.root("性能 · 3/4").await;

    panel
        .send(
            "settings.updated",
            json!({"settings": {"show_perf_capsule": false}}),
        )
        .await;
    let (items, root) = panel.view("性能 · 3/4").await;
    assert_eq!(
        items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["context", "cache", "account"]
    );
    assert_eq!(nodes(&root, "stat")[1]["value"], "48.2");
    panel
        .send(
            "settings.updated",
            json!({"settings": {"show_footer": false}}),
        )
        .await;
    assert!(panel.view("性能 · 3/4").await.0.is_empty());

    for (action, page) in [
        ("page_next", "额度 · 测试执行器 · 4/4"),
        ("page_next", "上下文 · 1/4"),
        ("page_prev", "额度 · 测试执行器 · 4/4"),
    ] {
        panel.action(action, None).await;
        panel.root(page).await;
    }
    panel.finish().await;
}

#[tokio::test]
async fn legacy_cache_counts_are_normalized_on_context_and_cache_pages() {
    let mut panel = Panel::start(json!([{"id": "session", "usage": {
        "last_turn": {"input_tokens": 50200, "cached_input_tokens": 882000, "output_tokens": 8200},
        "session_total": {"input_tokens": 216892, "cached_input_tokens": 2360262,
            "output_tokens": 28383, "reasoning_tokens": 12921, "total_tokens": 2605537},
    }}]), json!([]), json!([])).await;
    panel.visibility(true).await;
    let (items, root) = panel.view("上下文 · 1/4").await;
    assert_eq!(items[0].label, "缓存 95%");
    assert_eq!(
        items[0].tooltip.as_deref(),
        Some("本轮缓存命中 882,000 / 932,200")
    );
    assert_eq!(nodes(&root, "stat")[1]["value"], "932.2k / 8.2k");
    assert_eq!(row(&root, "累计输入"), "2.6M");
    panel.action("page_next", None).await;
    let root = panel.root("缓存 · 2/4").await;
    assert_eq!(row(&root, "本轮未命中"), "50.2k");
    assert_eq!(row(&root, "累计总输入"), "2.6M");
    assert_eq!(nodes(&root, "stat")[1]["value"], "92%");
    assert!(row(&root, "本轮缓存写入").is_null());

    // 历史数据的缓存命中少于未缓存输入，需要用总计识别旧口径。
    panel
        .send(
            "core.session_updated",
            json!({"session": {"id": "session", "usage": {
                "last_turn": {"input_tokens": 60000, "cached_input_tokens": 40000,
                    "cache_write_tokens": 2000, "output_tokens": 5000, "total_tokens": 107000}
            }}}),
        )
        .await;
    let (items, root) = panel.view("缓存 · 2/4").await;
    assert_eq!(items[0].label, "缓存 39%");
    assert_eq!(nodes(&root, "stat")[0]["value"], "40k");
    assert_eq!(row(&root, "本轮未命中"), "62k");
    assert_eq!(row(&root, "本轮缓存写入"), "2k");
    panel.action("page_prev", None).await;
    let root = panel.root("上下文 · 1/4").await;
    assert_eq!(nodes(&root, "stat")[1]["value"], "102k / 5k");
    panel.finish().await;
}

#[tokio::test]
async fn performance_page_displays_durations_rates_reasoning_and_missing_values() {
    let mut panel = Panel::start(json!([{"id": "session", "usage": {
        "last_turn": {"input_tokens": 1000, "output_tokens": 100, "reasoning_tokens": 80, "total_tokens": 1100},
        "last_turn_metrics": {"ttft_ms": 850, "first_text_ms": 910, "duration_ms": 2350,
            "generation_ms": 1070, "tool_and_wait_ms": 430, "startup_ms": 200,
            "output_tps": 48.2, "tool_calls": 2, "output_tokens": 200, "reasoning_tokens": 40},
    }}]), json!([]), json!([])).await;
    panel.visibility(true).await;
    panel.view("上下文 · 1/4").await;
    panel.action("open_panel", Some("perf")).await;
    let root = panel.root("性能 · 3/4").await;
    panel.popover(true).await;
    let stats = nodes(&root, "stat");
    assert_eq!(stats[0]["label"], "TTFT 首响");
    assert_eq!(stats[0]["value"], "0.85s");
    assert_eq!(stats[0]["hint"], "含思考");
    assert_eq!(stats[1]["value"], "48.2");
    assert_eq!(stats[1]["unit"], "tok/s");
    assert_eq!(stats[1]["hint"], "TPOT 21 ms/tok");
    assert_eq!(row(&root, "首正文 (TTFAT)"), "0.91s");
    assert_eq!(row(&root, "本轮总耗时"), "2.35s · 启动 200ms");
    assert_eq!(row(&root, "净生成 / 工具等待"), "1.07s / 430ms · 2 次");
    assert_eq!(row(&root, "推理占比"), "20%");
    assert!(nodes(&root, "text")
        .iter()
        .any(|node| node["value"] == "速率已扣除工具与等待耗时"));

    for usage in [json!({}), json!({"last_turn_metrics": null})] {
        panel
            .send(
                "core.session_updated",
                json!({"session": {"id": "session", "usage": usage}}),
            )
            .await;
        let (items, root) = panel.view("性能 · 3/4").await;
        assert!(items.is_empty());
        assert!(nodes(&root, "stat").is_empty());
        assert!(nodes(&root, "text")
            .iter()
            .any(|node| node["value"] == "执行器尚未提供本轮性能指标"));
    }
    for (metrics, capsule, ttft, tps, reasoning) in [
        (
            json!({"ttft_ms": 420}),
            "420ms",
            "420ms",
            "未提供",
            Value::Null,
        ),
        (
            json!({"output_tps": 12.5, "output_tokens": 100}),
            "12 tok/s",
            "未提供",
            "12.5",
            Value::Null,
        ),
        (
            json!({"ttft_ms": 0, "output_tps": 0.0, "tool_calls": 0, "generation_ms": 0,
                "tool_and_wait_ms": 0, "output_tokens": 0, "reasoning_tokens": 0}),
            "0 tok/s · 0ms",
            "0ms",
            "0.0",
            Value::Null,
        ),
        (
            json!({"ttft_ms": 420, "output_tokens": 100, "reasoning_tokens": 0}),
            "420ms",
            "420ms",
            "未提供",
            json!("0%"),
        ),
    ] {
        panel
            .send(
                "core.session_updated",
                json!({"session": {"id": "session", "usage": {
                    "last_turn": {"output_tokens": 100, "reasoning_tokens": 80},
                    "last_turn_metrics": metrics,
                }}}),
            )
            .await;
        let (items, root) = panel.view("性能 · 3/4").await;
        let stats = nodes(&root, "stat");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, capsule);
        assert_eq!(stats[0]["value"], ttft);
        assert_eq!(stats[1]["value"], tps);
        assert_eq!(row(&root, "首正文 (TTFAT)"), "未提供");
        assert_eq!(row(&root, "推理占比"), &reasoning);
        if tps == "0.0" {
            assert!(stats[1]["hint"].is_null());
            assert_eq!(row(&root, "净生成 / 工具等待"), "0ms / 0ms · 0 次");
        }
    }
    panel.finish().await;
}

#[tokio::test]
async fn quota_pages_group_runners_split_windows_and_refresh_the_visible_runner() {
    let mut panel = Panel::start(
        json!([{"id": "session", "runner_id": "agy", "model": "gemini-pro"}]),
        json!([{"id": "codex", "display_name": "Codex"}, {"id": "agy", "display_name": "Antigravity"}]),
        json!([
            {"runner_id": "agy", "state": "ok", "plan": {"label": "Pro"}, "limits": [
                {"label": "Claude / GPT · 主要额度", "window_minutes": 300, "used_percent": 0},
                {"label": "Claude / GPT · 次要额度", "window_minutes": 10080, "used_percent": 20},
                {"label": "Gemini · 主要额度", "window_minutes": 300, "used_percent": 5},
            ]},
            {"runner_id": "codex", "state": "ok", "limits": [
                {"label": "窗口 A", "used_percent": 1},
                {"label": "窗口 B", "used_percent": 2},
                {"label": "窗口 C", "used_percent": 3},
                {"label": "窗口 D", "used_percent": 4},
            ]},
        ]),
    ).await;
    panel.visibility(true).await;
    let (items, _) = panel.view("上下文 · 1/7").await;
    assert_eq!(items[0].label, "Gemini · 5 小时 5%");
    panel.action("open_panel", Some("quota")).await;
    panel.root("额度 · Antigravity (2/2) · 5/7").await;
    panel.popover(true).await;
    panel.action("page_prev", None).await;
    for (index, (page, expected, plan)) in [
        (
            "额度 · Antigravity (1/2) · 4/7",
            &["Claude / GPT · 5 小时", "Claude / GPT · 7 天"][..],
            true,
        ),
        (
            "额度 · Antigravity (2/2) · 5/7",
            &["Gemini · 5 小时"][..],
            true,
        ),
        (
            "额度 · Codex (1/2) · 6/7",
            &["窗口 A", "窗口 B", "窗口 C"][..],
            false,
        ),
        ("额度 · Codex (2/2) · 7/7", &["窗口 D"][..], false),
    ]
    .into_iter()
    .enumerate()
    {
        if index > 0 {
            panel.action("page_next", None).await;
        }
        let root = panel.root(page).await;
        let progress = nodes(&root, "progress");
        assert_eq!(
            progress
                .into_iter()
                .map(|node| node["label"].as_str().unwrap())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            row(&root, "套餐"),
            &if plan { json!("Pro") } else { Value::Null }
        );
        let refresh = nodes(&root, "button")[1];
        assert_eq!(refresh["action_id"], "refresh_accounts");
        assert_eq!(refresh["icon"], "refresh-cw");
        assert_eq!(refresh["icon_only"], true);
        if index == 0 {
            assert!(nodes(&root, "text")
                .iter()
                .any(|node| node["value"] == "尚未使用（未开始计时）"));
        }
    }
    panel.action("refresh_accounts", None).await;
    assert_eq!(
        panel.receive("core.refresh_account").await,
        json!({"runner_id": "codex"})
    );
    assert_eq!(
        panel.receive("app.toast").await["message"],
        "已请求刷新额度"
    );
    panel.action("open_panel", Some("quota")).await;
    panel.root("额度 · Antigravity (2/2) · 5/7").await;
    panel.popover(true).await;
    panel.action("page_prev", None).await;
    panel.root("额度 · Antigravity (1/2) · 4/7").await;
    panel.action("open_panel", Some("quota")).await;
    panel.root("额度 · Antigravity (2/2) · 5/7").await;
    panel.popover(true).await;
    panel.action("open_panel", Some("quota")).await;
    panel.popover(false).await;
    panel.visibility(false).await;
    panel
        .send(
            "core.session_updated",
            json!({"session": {"id": "background", "usage": {
                "context": {"used_tokens": 10, "window_tokens": 10}
            }}}),
        )
        .await;
    panel
        .send(
            "core.session_updated",
            json!({"session": {
                "id": "session", "runner_id": "agy", "model": "claude-opus"
            }}),
        )
        .await;
    let items = panel.items().await;
    assert_eq!(items[0].label, "Claude / GPT · 5 小时 0%");
    panel.action("open_panel", Some("quota")).await;
    panel.popover(true).await;
    panel.visibility(true).await;
    panel.root("额度 · Antigravity (1/2) · 4/7").await;
    panel.finish().await;
}
