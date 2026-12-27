use std::{path::Path, process::Stdio, time::Duration};

use serde_json::{json, Value};
use tether_plugins::{
    ContextRequirement, PluginManifest, PluginSlot, PopoverSize, RpcFrame, StatusItem, UiNode,
};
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
        let RpcFrame::Request { id, method, params } = panel.receive_frame().await else {
            panic!("启动时应查询当前业务焦点");
        };
        assert_eq!(method, "app.get_focus_context");
        assert_eq!(params, json!({}));
        let response = RpcFrame::ok(
            id,
            json!({
                "view":"command","workspace_id":"command-ws","session_id":"session","runner_ids":[]
            }),
        );
        panel.write(&response).await;
        assert!(panel.items().await.iter().all(|item| !item.active));
        panel
    }

    async fn send(&mut self, event: &str, params: Value) {
        self.write(&RpcFrame::event(event, params)).await;
    }

    async fn write(&mut self, frame: &RpcFrame) {
        let mut bytes = serde_json::to_vec(frame).unwrap();
        bytes.push(b'\n');
        self.input.write_all(&bytes).await.unwrap();
    }

    async fn receive(&mut self, expected: &str) -> Value {
        let frame = self.receive_frame().await;
        let RpcFrame::Event { event, params } = frame else {
            panic!("需要 {expected} 事件，收到 {frame:?}");
        };
        assert_eq!(event, expected);
        params
    }

    async fn receive_frame(&mut self) -> RpcFrame {
        let line = timeout(WAIT, self.output.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}: {line}"))
    }

    async fn view(&mut self, page: &str) -> (Vec<StatusItem>, Value) {
        let items = self.items().await;
        for item in &items {
            assert_eq!(
                item.active,
                item.payload.as_ref().unwrap()["panel"] == page,
                "{}",
                item.label
            );
        }
        (items, self.root(page).await)
    }

    async fn items(&mut self) -> Vec<StatusItem> {
        let params = self.receive("ui.set_status_items").await;
        serde_json::from_value(params["items"].clone()).unwrap()
    }

    async fn root(&mut self, page: &str) -> Value {
        let params = self.receive("ui.render").await;
        assert_eq!(params["slot"], json!(PluginSlot::Popover));
        let root: UiNode = serde_json::from_value(params["root"].clone()).unwrap();
        let root = serde_json::to_value(root).unwrap();
        let header = &root["children"][0];
        assert_eq!(header["direction"], "row");
        assert_eq!(header["children"][0]["value"], "用量面板");
        let buttons = nodes(header, "button");
        assert_eq!(buttons.len(), 3);
        for (button, action, icon) in [
            (buttons[0], "refresh_accounts", "refresh-cw"),
            (buttons[1], "open_analytics", "maximize-2"),
            (buttons[2], "close_panel", "close"),
        ] {
            assert_eq!(button["action_id"], action);
            assert_eq!(button["icon"], icon);
            assert_eq!(button["icon_only"], true);
            assert_eq!(button["tone"], "ghost");
            assert_eq!(button["size"], "xs");
        }
        let tabs = &root["children"][1];
        assert_eq!(tabs["kind"], "segmented");
        assert_eq!(tabs["selected"], page);
        assert_eq!(tabs["action_id"], "set_page");
        assert_eq!(tabs["full_width"], true);
        assert_eq!(
            tabs["options"],
            json!([
                {"value":"context","label":"上下文"},{"value":"cache","label":"缓存"},
                {"value":"perf","label":"性能"},{"value":"quota","label":"额度"}
            ])
        );
        assert!(nodes(&root, "scroll").is_empty());
        root
    }

    async fn quota_pages(&mut self, slots: usize) -> Vec<Value> {
        let total = slots.div_ceil(2);
        let (_, first) = self.view("quota").await;
        let mut pages = vec![first];
        for page in 1..=total {
            let root = pages.last().unwrap();
            let caption = format!("{page} / {total} 页 · {slots} 项额度");
            assert!(nodes(root, "text")
                .iter()
                .any(|node| node["value"] == caption));
            let next = nodes(root, "button")
                .into_iter()
                .find(|button| {
                    button["action_id"] == "quota_page" && button["payload"]["delta"] == 1
                })
                .unwrap();
            assert_eq!(next["disabled"] == true, page == total);
            if page < total {
                self.send("ui.action", json!({
                    "action_id":"quota_page", "source":"slot", "slot":"popover", "payload":next["payload"]
                })).await;
                pages.push(self.root("quota").await);
            }
        }
        // 切换业务焦点时保留页码，翻回首页再比较下一轮排序。
        for previous in pages[..total - 1].iter().rev() {
            self.send("ui.action", json!({
                "action_id":"quota_page", "source":"slot", "slot":"popover", "payload":{"delta":-1}
            })).await;
            assert_eq!(self.root("quota").await, *previous);
        }
        pages
    }

    async fn action(&mut self, id: &str, target: Option<&str>) {
        let (source, slot, payload) = match target {
            Some(page) if id == "set_page" => ("slot", json!("popover"), json!({"value":page})),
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
        if !visible {
            assert!(self.items().await.iter().all(|item| !item.active));
        }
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

fn quota_cards(root: &Value) -> Vec<&Value> {
    nodes(root, "box")
        .into_iter()
        .filter(|node| {
            node["key"]
                .as_str()
                .is_some_and(|key| key.starts_with("quota-card-"))
        })
        .collect()
}

fn meters(root: &Value) -> Vec<&Value> {
    nodes(root, "chart")
        .into_iter()
        .filter(|chart| chart["variant"] == "meter")
        .flat_map(|chart| chart["items"].as_array().unwrap())
        .collect()
}

fn row<'a>(root: &'a Value, label: &str) -> &'a Value {
    nodes(root, "key_value")
        .into_iter()
        .flat_map(|table| table["items"].as_array().unwrap())
        .find(|item| item["key"] == label)
        .map_or(&Value::Null, |item| &item["value"])
}

#[tokio::test]
async fn capsules_open_switch_and_close_segmented_popover() {
    let manifest: PluginManifest =
        toml::from_str(include_str!("../../../plugins/usage-panel/plugin.toml")).unwrap();
    assert_eq!(
        manifest.slots,
        [
            PluginSlot::Popover,
            PluginSlot::RightPanel,
            PluginSlot::CommandTab
        ]
    );
    assert_eq!(manifest.popover_size, PopoverSize::Md);
    assert!(!manifest.popover_header);
    assert!(!manifest.panel_header);
    assert_eq!(manifest.entries.header_actions.len(), 1);
    assert_eq!(manifest.entries.header_actions[0].id, "usage_summary");
    assert_eq!(
        manifest.entries.header_actions[0].requires,
        [ContextRequirement::Runners]
    );
    assert!(manifest.subscribe.iter().any(|topic| topic == "focus"));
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
    let (items, root) = panel.view("context").await;
    let ring = nodes(&root, "chart")[0];
    assert_eq!(ring["variant"], "ring");
    assert_eq!(ring["key"], "ctx-ring");
    assert_eq!(ring["value_label"], "34%");
    assert!((ring["value"].as_f64().unwrap() - 91200. / 272000.).abs() < 1e-6);
    assert_eq!(items[0].tooltip.as_deref(), Some("上下文占用 91.2k / 272k"));
    assert_eq!(row(&root, "剩余空间"), "180.8k");
    assert_eq!(nodes(&root, "stat")[0]["value"], "34%");
    assert_eq!(nodes(&root, "stat")[0]["unit"], "91.2k / 272k");
    assert_eq!(items.len(), 4);
    assert_eq!(items[0].tone.as_deref(), Some("warning"));
    assert_eq!(items[1].tone.as_deref(), Some("muted"));
    for (item, (id, label, target, icon)) in items.iter().zip([
        ("context", "上下文 34%", "context", "layers"),
        ("cache", "缓存 60%", "cache", "archive"),
        ("perf", "48 tok/s", "perf", "clock"),
        ("account", "额度 58%", "quota", "gauge"),
    ]) {
        assert_eq!(item.id, id);
        assert_eq!(item.label, label);
        assert_eq!(item.icon.as_deref(), Some(icon));
        assert!(item.popover_trigger);
        assert_eq!(item.action_id.as_deref(), Some("open_panel"));
        assert_eq!(item.payload, Some(json!({"panel": target})));
    }

    assert!(items[2]
        .tooltip
        .as_ref()
        .unwrap()
        .contains("TTFT 首响 0.9s"));
    panel.action("open_panel", Some("cache")).await;
    panel.view("cache").await;
    panel.action("open_panel", Some("perf")).await;
    panel.view("perf").await;
    panel.action("open_panel", Some("perf")).await;
    panel.popover(false).await;
    panel.visibility(false).await;
    panel.action("open_panel", Some("perf")).await;
    panel.popover(true).await;
    panel.visibility(true).await;
    panel.view("perf").await;

    panel
        .send(
            "settings.updated",
            json!({"settings": {"show_perf_capsule": false}}),
        )
        .await;
    let (items, root) = panel.view("perf").await;
    assert_eq!(
        items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["context", "cache", "account"]
    );
    assert_eq!(nodes(&root, "stat")[1]["value"], "48.2");
    assert_eq!(row(&root, "每个 token 耗时"), "21 ms/tok");
    panel
        .send(
            "settings.updated",
            json!({"settings": {"show_footer": false}}),
        )
        .await;
    assert!(panel.view("perf").await.0.is_empty());

    for page in ["quota", "context", "quota"] {
        panel.action("set_page", Some(page)).await;
        panel.view(page).await;
    }
    panel.action("close_panel", None).await;
    assert_eq!(panel.receive("ui.set_popover").await, json!({"open":false}));
    panel.visibility(false).await;
    panel.finish().await;
}

#[tokio::test]
async fn right_panel_surface_renders_native_gauges_trend_and_runner_quota() {
    let mut panel = Panel::start(
        json!([{"id":"session","runner_id":"sample","usage":{"context":{"used_tokens":25,"window_tokens":100}}}]),
        json!([{"id":"sample","display_name":"测试执行器"}]),
        json!([{"runner_id":"sample","state":"ok","limits":[{"label":"每日","used_percent":80}]}])
    ).await;
    panel
        .send(
            "ui.surface_changed",
            json!({"entry_id":"usage_summary","mode":"panel","visible":true}),
        )
        .await;
    let frame = panel.receive("ui.render").await;
    assert_eq!(frame["slot"], "right_panel");
    let tree: UiNode = serde_json::from_value(frame["root"].clone()).unwrap();
    let root = serde_json::to_value(tree).unwrap();
    assert_eq!(root["grow"], true);
    assert_eq!(root["node_style"]["gap"], 0.0);
    let parts = root["children"].as_array().unwrap();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[0]["key"], "right-panel-header");
    assert_eq!(parts[0]["node_style"]["height"], 42.0);
    assert_eq!(parts[0]["node_style"]["flex_shrink"], 0.0);
    assert!(nodes(&parts[0], "button")
        .iter()
        .any(|button| button["action_id"] == "close_right_panel"));
    assert_eq!(parts[1]["kind"], "divider");
    assert_eq!(parts[2]["kind"], "scroll");
    assert_eq!(parts[2]["grow"], true);
    assert_eq!(
        parts[2]["children"][0]["node_style"]["padding"],
        json!([12.0, 12.0, 16.0, 12.0])
    );
    let charts = nodes(&root, "chart");
    let ring = charts
        .iter()
        .find(|c| c["key"] == "panel-ctx-ring")
        .unwrap();
    assert_eq!(ring["variant"], "ring");
    assert_eq!(ring["value_label"], "25%");
    let trend = charts.iter().find(|c| c["key"] == "panel-7d-bar").unwrap();
    assert_eq!(trend["variant"], "bar");
    assert_eq!(trend["groups"].as_array().unwrap().len(), 7);
    assert_eq!(meters(&root)[0]["value_label"], "20%");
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
    let (items, root) = panel.view("context").await;
    assert_eq!(items[0].label, "缓存 95%");
    assert_eq!(
        items[0].tooltip.as_deref(),
        Some("本轮缓存命中 882,000 / 932,200")
    );
    assert_eq!(row(&root, "本轮输入"), "932.2k");
    assert_eq!(row(&root, "本轮输出"), "8.2k");
    assert_eq!(row(&root, "累计输入"), "2.6M");
    panel.action("set_page", Some("cache")).await;
    let (_, root) = panel.view("cache").await;
    assert_eq!(row(&root, "本轮未命中"), "50.2k");
    assert_eq!(row(&root, "累计总输入"), "2.6M");
    assert_eq!(row(&root, "累计命中率"), "92%");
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
    let (items, root) = panel.view("cache").await;
    assert_eq!(items[0].label, "缓存 39%");
    assert_eq!(row(&root, "本轮命中"), "40k");
    assert_eq!(row(&root, "本轮未命中"), "62k");
    assert_eq!(row(&root, "本轮缓存写入"), "2k");
    panel.action("set_page", Some("context")).await;
    let (_, root) = panel.view("context").await;
    assert_eq!(row(&root, "本轮输入"), "102k");
    assert_eq!(row(&root, "本轮输出"), "5k");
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
    panel.view("context").await;
    panel.action("open_panel", Some("perf")).await;
    let (_, root) = panel.view("perf").await;
    let metrics = nodes(&root, "stat");
    assert_eq!(metrics[0]["label"], "首响 TTFT");
    assert_eq!(metrics[0]["value"], "0.85s");
    assert_eq!(metrics[1]["label"], "净速率");
    assert_eq!(metrics[1]["unit"], "tok/s");
    assert_eq!(nodes(&root, "stat")[1]["value"], "48.2");
    assert_eq!(row(&root, "每个 token 耗时"), "21 ms/tok");
    for (key, value) in [
        ("首正文", "0.91s"),
        ("本轮总耗时", "2.35s"),
        ("启动", "200ms"),
        ("净生成", "1.07s"),
        ("工具等待", "430ms"),
        ("工具调用", "2 次"),
    ] {
        assert_eq!(row(&root, key), value);
    }
    assert_eq!(row(&root, "推理占比"), "20%");
    assert!(nodes(&root, "text")
        .iter()
        .any(|node| node["value"] == "净速率已扣除工具与等待耗时"));

    for usage in [json!({}), json!({"last_turn_metrics": null})] {
        panel
            .send(
                "core.session_updated",
                json!({"session": {"id": "session", "usage": usage}}),
            )
            .await;
        let (items, root) = panel.view("perf").await;
        assert!(items.is_empty());
        assert!(nodes(&root, "key_value").is_empty());
        assert_eq!(
            nodes(&root, "empty_state")[0]["title"],
            "发送首条消息后显示用量统计"
        );
        let guide = nodes(&root, "button")
            .into_iter()
            .find(|n| n["action_id"] == "set_page")
            .unwrap();
        assert_eq!(guide["payload"], json!({"value":"quota"}));
        assert_eq!(guide["label"], "查看执行器额度");
    }
    panel
        .send(
            "core.session_updated",
            json!({"session":{"id":"session","usage":{"last_turn":{"output_tokens":3}}}}),
        )
        .await;
    let (_, root) = panel.view("perf").await;
    assert!(nodes(&root, "text")
        .iter()
        .any(|n| n["value"] == "执行器尚未提供本轮性能指标"));
    for (metrics, capsule, ttft, tps, reasoning) in [
        (
            json!({"ttft_ms": 420}),
            "首响 420ms",
            "420ms",
            "—",
            Value::Null,
        ),
        (
            json!({"output_tps": 12.5, "output_tokens": 100}),
            "12 tok/s",
            "—",
            "12.5",
            Value::Null,
        ),
        (
            json!({"ttft_ms": 0, "output_tps": 0.0, "tool_calls": 0, "generation_ms": 0,
                "tool_and_wait_ms": 0, "output_tokens": 0, "reasoning_tokens": 0}),
            "0 tok/s",
            "0ms",
            "0.0",
            Value::Null,
        ),
        (
            json!({"ttft_ms": 420, "output_tokens": 100, "reasoning_tokens": 0}),
            "首响 420ms",
            "420ms",
            "—",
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
        let (items, root) = panel.view("perf").await;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, capsule);
        let stats = nodes(&root, "stat");
        assert_eq!(stats[0]["value"], ttft);
        assert_eq!(stats[1]["value"], tps);
        assert!(row(&root, "首正文").is_null());
        if tps == "12.5" {
            assert_eq!(row(&root, "每个 token 耗时"), "80 ms/tok");
        }
        assert_eq!(row(&root, "推理占比"), &reasoning);
        if tps == "0.0" {
            assert_eq!(row(&root, "净生成"), "0ms");
            assert_eq!(row(&root, "工具等待"), "0ms");
            assert_eq!(row(&root, "工具调用"), "0 次");
            assert!(row(&root, "每个 token 耗时").is_null());
        }
    }
    panel.finish().await;
}

#[tokio::test]
async fn quota_paginates_windows_and_refreshes_all_available_runners() {
    let mut panel = Panel::start(
        json!([{"id":"session","runner_id":"agy","model":"gemini-pro"}]),
        json!([
            {"id":"codex","display_name":"Codex","available":true},
            {"id":"agy","display_name":"Antigravity","available":true},
            {"id":"offline","display_name":"离线执行器","available":false}
        ]),
        json!([
            {"runner_id":"agy","state":"ok","plan":{"label":"Pro"},"limits":[
                {"label":"Claude / GPT · 主要额度","window_minutes":300,"used_percent":0},
                {"label":"Claude / GPT · 次要额度","window_minutes":10080,"used_percent":20},
                {"label":"Gemini Pro · 主要额度","window_minutes":300,"used_percent":5},
                {"label":"Gemini Flash","used_percent":40}
            ]},
            {"runner_id":"codex","state":"ok","limits":[
                {"label":"GPT","window_minutes":300,"used_percent":80},
                {"label":"GPT","window_minutes":10080,"used_percent":95},
                {"label":"已用完","reached":true},
                {"label":"未上报"}
            ]}
        ]),
    )
    .await;
    panel.visibility(true).await;
    let (items, empty) = panel.view("context").await;
    assert_eq!(
        nodes(&empty, "empty_state")[0]["title"],
        "发送首条消息后显示用量统计"
    );
    assert_eq!(items[0].label, "额度 95%");
    assert!(items[0]
        .tooltip
        .as_deref()
        .unwrap()
        .contains("Claude / GPT · 每周 · 剩余 80%"));
    let guide = nodes(&empty, "button")
        .into_iter()
        .find(|node| node["action_id"] == "set_page")
        .unwrap();
    panel
        .action("set_page", guide["payload"]["value"].as_str())
        .await;
    // 每页两项，两组各四个额度窗口，最后一页为离线执行器。
    let pages = panel.quota_pages(9).await;
    for (page, (id, name)) in pages.iter().zip([
        ("agy", "Antigravity"),
        ("agy", "Antigravity"),
        ("codex", "Codex"),
        ("codex", "Codex"),
        ("offline", "离线执行器"),
    ]) {
        let groups = quota_cards(page);
        assert_eq!(groups.len(), 1);
        let card = groups[0];
        assert_eq!(nodes(card, "text")[0]["value"], name);
        if id == "offline" {
            assert!(nodes(card, "text")
                .iter()
                .any(|node| node["value"] == "尚未获取"));
            assert!(nodes(card, "chart").is_empty());
            continue;
        }
        if id == "agy" {
            assert_eq!(nodes(card, "badge")[0]["label"], "Pro");
        }
        let charts = nodes(card, "chart");
        assert_eq!(charts.len(), 1);
        let chart = charts[0];
        assert_eq!(chart["key"], format!("quota-meter-{id}"));
        assert_eq!(chart["variant"], "meter");
        assert_eq!(chart["items"].as_array().unwrap().len(), 2);
    }
    let bars: Vec<_> = pages.iter().flat_map(meters).collect();
    assert_eq!(bars.len(), 8);
    for (bar, (label, remaining, color)) in bars.iter().zip([
        ("Claude / GPT · 5 小时", 100, "$accent"),
        ("Claude / GPT · 每周", 80, "$accent"),
        ("Gemini Pro · 5 小时", 95, "$accent"),
        ("Gemini Flash", 60, "$accent"),
        ("GPT · 5 小时", 20, "$status.warning"),
        ("GPT · 7 天", 5, "$status.error"),
        ("已用完", 0, "$status.error"),
    ]) {
        assert_eq!(bar["title"], label);
        assert_eq!(bar["value_label"], format!("{remaining}%"));
        assert!((bar["value"].as_f64().unwrap() - f64::from(remaining) / 100.).abs() < 1e-6);
        assert_eq!(bar["color"], color);
    }
    assert_eq!(bars[0]["reset"], "未计时");
    assert_eq!(bars[7]["value_label"], "—");
    assert_eq!(bars[7]["value"].as_f64(), Some(0.));
    assert_eq!(bars[7]["color"], "$text.secondary");
    panel.action("refresh_accounts", None).await;
    let mut requests = Vec::new();
    for runner in ["codex", "agy"] {
        let RpcFrame::Request { id, method, params } = panel.receive_frame().await else {
            panic!("额度刷新必须发送带响应的请求");
        };
        assert_eq!(method, "core.refresh_account");
        assert_eq!(params, json!({"runner_id":runner}));
        requests.push((id, runner));
    }
    assert_eq!(
        panel.receive("app.toast").await["message"],
        "已请求刷新额度"
    );
    let refreshing = |root: &Value| {
        let refresh = nodes(root, "button")[0];
        refresh["disabled"] == true && refresh["tooltip"] == "正在刷新额度…"
    };
    assert!(refreshing(&panel.root("quota").await));
    while let Some((id, runner)) = requests.pop() {
        panel
            .write(&RpcFrame::ok(id, json!({"runner_id":runner})))
            .await;
        assert_eq!(refreshing(&panel.root("quota").await), !requests.is_empty());
    }
    panel.action("open_panel", Some("quota")).await;
    panel.popover(false).await;
    panel.visibility(false).await;
    panel
        .send(
            "core.session_updated",
            json!({"session":{"id":"background","runner_id":"codex"}}),
        )
        .await;
    panel
        .send(
            "core.session_updated",
            json!({"session":{"id":"session","runner_id":"agy","model":"claude-opus"}}),
        )
        .await;
    assert_eq!(panel.items().await[0].label, "额度 100%");
    panel.action("open_panel", Some("quota")).await;
    panel.popover(true).await;
    panel.visibility(true).await;
    panel.view("quota").await;
    panel.finish().await;
}

#[tokio::test]
async fn footer_and_visible_bars_use_remaining_quota_and_inclusive_alert_thresholds() {
    let mut panel = Panel::start(
        json!([{"id":"session","runner_id":"codex"}]),
        json!([]),
        json!([]),
    )
    .await;
    panel.action("open_panel", Some("quota")).await;
    panel.popover(true).await;
    panel.visibility(true).await;
    assert!(panel.view("quota").await.0.is_empty());
    for (used, reached, remaining, tone) in [
        (79, false, 21, "muted"),
        (80, false, 20, "warning"),
        (94, false, 6, "warning"),
        (95, false, 5, "danger"),
        (100, false, 0, "danger"),
        (10, true, 0, "danger"),
    ] {
        panel
            .send(
                "core.account_updated",
                json!({"account":{"runner_id":"codex","state":"ok","limits":[
                    {"label":"主要额度","window_minutes":300,"used_percent":used,"reached":reached}
                ]}}),
            )
            .await;
        let (items, root) = panel.view("quota").await;
        assert_eq!(items[0].id, "account");
        assert_eq!(items[0].label, format!("额度 {remaining}%"));
        assert_eq!(items[0].tone.as_deref(), Some(tone));
        assert_eq!(meters(&root)[0]["value_label"], format!("{remaining}%"));
    }
    panel.finish().await;
}

#[tokio::test]
async fn group_focus_and_explicit_member_focus_keep_the_command_footer_independent() {
    let mut panel = Panel::start(
        json!([
            {"id":"session","runner_id":"first","usage":{"context":{"used_tokens":12,"window_tokens":100}}},
            {"id":"member","runner_id":"second","usage":{"context":{"used_tokens":34,"window_tokens":100}}}
        ]),
        json!([
            {"id":"first","display_name":"指挥台","available":false},
            {"id":"second","display_name":"成员乙","available":true},
            {"id":"third","display_name":"成员甲","available":false}
        ]),
        json!([{"runner_id":"third","state":"ok","plan":{"label":"Pro"},
                "limits":[{"label":"每周","used_percent":15}]}]),
    ).await;
    panel.visibility(true).await;
    let (items, root) = panel.view("context").await;
    assert_eq!(items[0].label, "上下文 12%");
    assert_eq!(row(&root, "剩余空间"), "88");
    let mut group = json!({"view":"plugin:agent-group","workspace_id":"group-ws","session_id":null,
                         "runner_ids":["third","second","third"]});
    panel.send("app.focus_changed", group.clone()).await;
    let quota = panel.quota_pages(3).await;
    let names = |pages: &[Value]| {
        pages
            .iter()
            .flat_map(quota_cards)
            .map(|card| nodes(card, "text")[0]["value"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&quota), ["成员甲", "成员乙", "指挥台"]);
    assert_eq!(nodes(&quota[0], "badge")[0]["label"], "Pro");
    assert_eq!(meters(&quota[0])[0]["value_label"], "85%");
    panel.action("refresh_accounts", None).await;
    let RpcFrame::Request { id, method, params } = panel.receive_frame().await else {
        panic!("没有刷新额度")
    };
    assert_eq!(method, "core.refresh_account");
    assert_eq!(params, json!({"runner_id":"second"}));
    panel.receive("app.toast").await;
    panel.root("quota").await;
    panel.write(&RpcFrame::ok(id, json!({}))).await;
    panel.root("quota").await;

    panel.action("set_page", Some("context")).await;
    let (_, empty) = panel.view("context").await;
    assert_eq!(
        nodes(&empty, "empty_state")[0]["title"],
        "选择会话后查看用量"
    );
    group["session_id"] = json!("member");
    panel.send("app.focus_changed", group).await;
    assert_eq!(row(&panel.view("context").await.1, "剩余空间"), "66");
    panel.send("core.usage_updated",json!({"session_id":"member","usage":{"context":{"used_tokens":47,"window_tokens":100}}})).await;
    assert_eq!(row(&panel.root("context").await, "剩余空间"), "53");
    panel.action("set_page", Some("quota")).await;
    assert_eq!(
        names(&panel.quota_pages(3).await),
        ["成员乙", "成员甲", "指挥台"]
    );
    panel
        .send(
            "core.session_updated",
            json!({"session":{"id":"session","runner_id":"first",
             "usage":{"context":{"used_tokens":72,"window_tokens":100}}}}),
        )
        .await;
    assert_eq!(panel.items().await[0].label, "上下文 72%");
    panel.send("app.focus_changed",json!({"view":"command","workspace_id":"command-ws","session_id":"session","runner_ids":["third","first"]})).await;
    assert_eq!(
        names(&panel.quota_pages(3).await),
        ["指挥台", "成员甲", "成员乙"]
    );
    panel.action("set_page", Some("context")).await;
    assert_eq!(row(&panel.view("context").await.1, "剩余空间"), "28");
    panel.finish().await;
}

#[tokio::test]
async fn analytics_tab_opens_requeries_filters_and_navigates() {
    let mut panel = Panel::start(
        json!([{"id":"session","title":"示例","runner_id":"alpha","workspace_id":"project","usage":{"session_total":{"total_tokens":12}}}]),
        json!([{"id":"alpha"},{"id":"beta"}]),
        json!([{"runner_id":"alpha","state":"ok","limits":[{"id":"week","used_percent":30}]}]),
    ).await;
    panel.visibility(true).await;
    panel.view("context").await;
    panel.action("open_analytics", None).await;
    assert_eq!(panel.receive("ui.set_popover").await, json!({"open":false}));
    assert_eq!(
        panel.receive("ui.set_command_tab").await,
        json!({"open":true,"focus":true,"title":"用量分析","icon":"gauge"})
    );
    let tab = |params: Value| {
        assert_eq!(params["slot"], "command_tab");
        let root = params["root"].clone();
        serde_json::from_value::<UiNode>(root.clone()).unwrap();
        assert_eq!(root["grow"], true);
        assert_eq!(nodes(&root, "scroll").len(), 1);
        root
    };
    let first = tab(panel.receive("ui.render").await);
    assert_eq!(nodes(&first, "empty_state").len(), 1);
    panel.visibility(false).await;
    panel
        .send(
            "core.usage_updated",
            json!({"session_id":"session","usage":{"session_total":{"total_tokens":19}}}),
        )
        .await;
    panel.items().await;
    panel
        .send(
            "ui.slot_state",
            json!({"slot":"command_tab","visible":true}),
        )
        .await;
    let latest = tab(panel.receive("ui.render").await);
    assert_eq!(nodes(&latest, "stat")[0]["value"], "7");
    panel.send("ui.action", json!({
        "slot":"command_tab","source":"slot","action_id":"analysis_days","payload":{"value":"1"}
    })).await;
    let mut root = tab(panel.receive("ui.render").await);
    assert!(nodes(&root, "segmented")
        .iter()
        .any(|node| node["action_id"] == "analysis_days" && node["selected"] == "1"));
    for (action, value, count) in [
        ("analysis_workspace", "project", 1),
        ("analysis_source", "bot", 0),
        ("analysis_source", "local", 1),
        ("analysis_runner", "beta", 0),
        ("analysis_runner", "alpha", 1),
    ] {
        let trigger = nodes(&root, "button")
            .into_iter()
            .find(|n| n["action_id"] == "analysis_filter" && n["payload"]["value"] == action)
            .unwrap();
        panel.send("ui.action", json!({
            "slot":"command_tab","source":"slot","action_id":trigger["action_id"],"payload":trigger["payload"]
        })).await;
        let expanded = tab(panel.receive("ui.render").await);
        let option = nodes(&expanded, "button")
            .into_iter()
            .find(|n| n["action_id"] == action && n["payload"]["value"] == value)
            .unwrap();
        panel.send("ui.action", json!({
            "slot":"command_tab","source":"slot","action_id":option["action_id"],"payload":option["payload"]
        })).await;
        root = tab(panel.receive("ui.render").await);
        assert!(nodes(&root, "button")
            .iter()
            .any(|n| n["key"] == action && n["label"] == option["label"]));
        assert!(!nodes(&root, "button")
            .iter()
            .any(|n| n["action_id"] == action));
        let rows: Vec<_> = nodes(&root, "box")
            .into_iter()
            .filter(|n| n["action_id"] == "analysis_session")
            .collect();
        assert_eq!(rows.len(), count);
        if value == "alpha" {
            panel.send("ui.action",json!({"slot":"command_tab","action_id":"analysis_session","payload":rows[0]["payload"]})).await;
            assert_eq!(
                panel.receive("app.navigate").await,
                json!({"view":"command","session_id":"session"})
            );
        }
    }
    panel.finish().await;
}
