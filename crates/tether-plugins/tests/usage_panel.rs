use std::{path::Path, process::Stdio, time::Duration};

use serde_json::{json, Value};
use tether_plugins::{
    ContextRequirement, PluginManifest, PluginSlot, PopoverSize, RpcFrame, StatusItem, SurfaceMode,
    UiNode,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(5);

struct Panel {
    child: Child,
    badge: Value,
    footer_empty: bool,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
}

impl Panel {
    async fn start(sessions: Value, runners: Value, accounts: Value) -> Self {
        let mut child = Command::new("python3")
            .args(["-B", "main.py"])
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
            badge: Value::Null,
            footer_empty: true,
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
        loop {
            let line = timeout(WAIT, self.output.next_line())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let frame =
                serde_json::from_str(&line).unwrap_or_else(|error| panic!("{error}: {line}"));
            if let RpcFrame::Event { event, params } = &frame {
                if event == "ui.set_badge" {
                    assert_eq!(params["target"], "header");
                    assert_eq!(params["action_id"], "usage_summary");
                    self.badge = params.clone();
                    continue;
                }
            }
            return frame;
        }
    }

    async fn view(&mut self, expected_active: bool) -> (Vec<StatusItem>, Value) {
        let items = self.items().await;
        for item in &items {
            assert_eq!(item.active, expected_active, "{}", item.label);
        }
        (items, self.root().await)
    }

    async fn items(&mut self) -> Vec<StatusItem> {
        let params = self.receive("ui.set_status_items").await;
        let items: Vec<StatusItem> = serde_json::from_value(params["items"].clone()).unwrap();
        self.footer_empty = items.is_empty();
        items
    }

    async fn root(&mut self) -> Value {
        let params = self.receive("ui.render").await;
        assert_eq!(params["slot"], json!(PluginSlot::Popover));
        let root: UiNode = serde_json::from_value(params["root"].clone()).unwrap();
        let root = serde_json::to_value(root).unwrap();
        let header = &root["children"][0];
        assert_eq!(header["key"], "usage-header");
        assert_eq!(header["direction"], "row");
        assert_eq!(nodes(header, "icon")[0]["name"], "gauge");
        assert_eq!(nodes(header, "text")[0]["value"], "用量与额度");
        let buttons = nodes(header, "button");
        for (button, action, icon) in [
            (buttons[buttons.len() - 2], "refresh_accounts", "refresh-cw"),
            (buttons[buttons.len() - 1], "close_panel", "close"),
        ] {
            assert_eq!(button["action_id"], action);
            assert_eq!(button["icon"], icon);
            assert_eq!(button["icon_only"], true);
        }
        assert!(nodes(&root, "segmented").is_empty());
        assert!(nodes(&root, "scroll").is_empty());
        assert!(nodes(&root, "divider").is_empty());
        assert!(!nodes(&root, "button")
            .iter()
            .any(|n| n["icon"] == "maximize-2" || n["action_id"] == "open_analytics"));
        let serialized = root.to_string();
        assert!(!serialized.contains("工作区活跃会话"));
        assert!(!serialized.contains("ctx-ring"));
        assert!(!serialized.contains("cache-ring"));
        assert!(!serialized.contains("quota_runner"));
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
        if !visible && !self.footer_empty {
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

fn card_keys(root: &Value) -> Vec<&str> {
    quota_cards(root)
        .into_iter()
        .filter_map(|card| card["key"].as_str())
        .collect()
}

fn meter_counts(root: &Value) -> Vec<(&str, usize)> {
    nodes(root, "chart")
        .into_iter()
        .filter(|chart| chart["variant"] == "meter")
        .map(|chart| {
            (
                chart["key"].as_str().unwrap_or_default(),
                chart["items"].as_array().unwrap().len(),
            )
        })
        .collect()
}

#[tokio::test]
async fn capsules_toggle_quota_overview_popover() {
    let manifest: PluginManifest =
        toml::from_str(include_str!("../../../plugins/usage-panel/plugin.toml")).unwrap();
    assert_eq!(manifest.slots, [PluginSlot::Popover, PluginSlot::CommandTab]);
    assert_eq!(manifest.popover_size, PopoverSize::Lg);
    assert!(!manifest.popover_header);
    assert!(manifest.right_panel_width.is_none());
    assert_eq!(manifest.entries.header_actions.len(), 1);
    assert_eq!(manifest.entries.header_actions[0].id, "usage_summary");
    assert_eq!(
        manifest.entries.header_actions[0].surfaces,
        Some(vec![SurfaceMode::Card, SurfaceMode::Tab])
    );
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
            "session_total": {"total_tokens": 12400},
        }}]),
        json!([{"id": "sample", "display_name": "测试执行器"}]),
        json!([{"runner_id": "sample", "state": "ok", "limits": [
            {"label": "主要额度", "window_minutes": 300, "used_percent": 42}
        ]}]),
    )
    .await;
    panel.visibility(true).await;
    let (items, root) = panel.view(true).await;
    assert_eq!(card_keys(&root), ["quota-card-sample"]);
    assert_eq!(meters(&root)[0]["value_label"], "58%");
    assert_eq!(items.len(), 4);
    assert_eq!(items[0].tooltip.as_deref(), Some("上下文占用 91.2k / 272k"));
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

    // 任意底栏胶囊重复点击均切换浮卡开关，不再打开已移除的 right_panel。
    panel.action("open_panel", Some("cache")).await;
    panel.popover(false).await;
    panel.visibility(false).await;
    panel.action("open_panel", Some("perf")).await;
    panel.popover(true).await;
    panel.visibility(true).await;
    panel.view(true).await;

    panel
        .send(
            "settings.updated",
            json!({"settings": {"show_perf_capsule": false}}),
        )
        .await;
    let (items, _) = panel.view(true).await;
    assert_eq!(
        items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["context", "cache", "account"]
    );
    panel
        .send(
            "settings.updated",
            json!({"settings": {"show_footer": false}}),
        )
        .await;
    assert!(panel.view(true).await.0.is_empty());

    panel.action("close_panel", None).await;
    assert_eq!(panel.receive("ui.set_popover").await, json!({"open":false}));
    panel.visibility(false).await;
    panel.finish().await;
}

#[tokio::test]
async fn removed_right_panel_mode_is_ignored() {
    let mut panel = Panel::start(
        json!([{"id":"session","runner_id":"sample","usage":{"context":{"used_tokens":25,"window_tokens":100}}}]),
        json!([{"id":"sample","display_name":"测试执行器"}]),
        json!([{"runner_id":"sample","state":"ok","limits":[{"label":"每日","used_percent":80}]}]),
    )
    .await;
    panel
        .send(
            "ui.surface_changed",
            json!({"entry_id":"usage_summary","mode":"panel","visible":true}),
        )
        .await;
    panel
        .send(
            "ui.surface_changed",
            json!({"entry_id":"usage_summary","mode":"card","visible":true}),
        )
        .await;
    let (_, root) = panel.view(true).await;
    assert_eq!(card_keys(&root), ["quota-card-sample"]);
    assert_eq!(meters(&root)[0]["value_label"], "20%");
    panel.finish().await;
}

#[tokio::test]
async fn legacy_cache_counts_are_normalized_on_footer_without_rerendering_popover() {
    let mut panel = Panel::start(json!([{"id": "session", "usage": {
        "last_turn": {"input_tokens": 50200, "cached_input_tokens": 882000, "output_tokens": 8200},
        "session_total": {"input_tokens": 216892, "cached_input_tokens": 2360262,
            "output_tokens": 28383, "reasoning_tokens": 12921, "total_tokens": 2605537},
    }}]), json!([]), json!([])).await;
    panel.visibility(true).await;
    let (items, root) = panel.view(true).await;
    assert_eq!(items[0].label, "缓存 95%");
    assert_eq!(
        items[0].tooltip.as_deref(),
        Some("本轮缓存命中 882,000 / 932,200")
    );
    assert_eq!(nodes(&root, "empty_state")[0]["title"], "暂无已连接的 AI CLI");

    panel
        .send(
            "core.session_updated",
            json!({"session": {"id": "session", "usage": {
                "last_turn": {"input_tokens": 60000, "cached_input_tokens": 40000,
                    "cache_write_tokens": 2000, "output_tokens": 5000, "total_tokens": 107000}
            }}}),
        )
        .await;
    let items = panel.items().await;
    assert_eq!(items[0].label, "缓存 39%");
    panel.finish().await;
}

#[tokio::test]
async fn empty_usage_and_missing_metrics_fallback_cleanly() {
    let mut panel = Panel::start(json!([{"id": "session", "usage": {}}]), json!([]), json!([])).await;
    panel.visibility(true).await;
    assert!(panel.footer_empty);
    let root = panel.root().await;
    assert_eq!(nodes(&root, "empty_state")[0]["title"], "暂无已连接的 AI CLI");

    for (metrics, capsule) in [
        (json!({"ttft_ms": 420}), "首响 420ms"),
        (json!({"output_tps": 12.5, "output_tokens": 100}), "12 tok/s"),
        (json!({"ttft_ms": 0, "output_tps": 0.0}), "0 tok/s"),
    ] {
        panel
            .send(
                "core.session_updated",
                json!({"session": {"id": "session", "usage": {"last_turn_metrics": metrics}}}),
            )
            .await;
        let items = panel.items().await;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, capsule);
    }
    panel.finish().await;
}

#[tokio::test]
async fn quota_tiles_all_clis_and_refreshes_available() {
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
                {"label":"Gemini Pro · 主要额度","window_minutes":300,"used_percent":5}
            ]},
            {"runner_id":"codex","state":"ok","limits":[
                {"label":"GPT","window_minutes":300,"used_percent":80},
                {"label":"GPT","window_minutes":10080,"used_percent":95}
            ]}
        ]),
    )
    .await;
    panel.visibility(true).await;
    let (items, root) = panel.view(true).await;
    assert_eq!(items[0].label, "额度 95%");
    assert!(items[0]
        .tooltip
        .as_deref()
        .unwrap()
        .contains("Claude / GPT · 每周 · 剩余 80%"));
    assert_eq!(panel.badge["tone"], "danger");
    assert_eq!(
        card_keys(&root),
        ["quota-card-agy", "quota-card-codex", "quota-card-offline"]
    );
    assert_eq!(
        meter_counts(&root),
        [("quota-meter-agy", 2), ("quota-meter-codex", 2)]
    );
    assert!(nodes(quota_cards(&root)[0], "text")
        .iter()
        .any(|n| n["value"] == "+1"));
    assert!(nodes(quota_cards(&root)[2], "badge")
        .iter()
        .any(|n| n["label"] == "尚未获取"));
    assert_eq!(meters(quota_cards(&root)[1])[0]["color"], "$status.warning");
    assert_eq!(meters(quota_cards(&root)[1])[1]["color"], "$status.error");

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
        let refresh = nodes(root, "button")
            .into_iter()
            .find(|b| b["action_id"] == "refresh_accounts")
            .unwrap();
        refresh["disabled"] == true && refresh["tooltip"] == "正在刷新额度…"
    };
    assert!(refreshing(&panel.root().await));
    while let Some((id, runner)) = requests.pop() {
        panel
            .write(&RpcFrame::ok(id, json!({"runner_id":runner})))
            .await;
        assert_eq!(refreshing(&panel.root().await), !requests.is_empty());
    }
    panel.finish().await;
}

#[tokio::test]
async fn dual_cli_budget_expands_four_plus_two_and_four_plus_clis_show_extras() {
    let mut panel = Panel::start(
        json!([{"id":"session","runner_id":"agy"}]),
        json!([
            {"id":"agy","display_name":"Antigravity","available":true},
            {"id":"codex","display_name":"Codex","available":true}
        ]),
        json!([
            {"runner_id":"agy","state":"ok","limits":[
                {"label":"W1","used_percent":10},{"label":"W2","used_percent":20},
                {"label":"W3","used_percent":30},{"label":"W4","used_percent":40}
            ]},
            {"runner_id":"codex","state":"ok","limits":[
                {"label":"C1","used_percent":50},{"label":"C2","used_percent":60}
            ]}
        ]),
    )
    .await;
    panel.visibility(true).await;
    let (_, two) = panel.view(true).await;
    assert_eq!(
        meter_counts(&two),
        [("quota-meter-agy", 4), ("quota-meter-codex", 2)]
    );

    panel
        .send(
            "core.runners_updated",
            json!({"runners":[
                {"id":"agy","display_name":"Antigravity","available":true},
                {"id":"codex","display_name":"Codex","available":true},
                {"id":"third","display_name":"Third","available":true},
                {"id":"fourth","display_name":"Fourth","available":false}
            ]}),
        )
        .await;
    let four = panel.root().await;
    assert_eq!(
        card_keys(&four),
        ["quota-card-agy", "quota-card-codex", "quota-card-third"]
    );
    assert!(nodes(&four, "box")
        .iter()
        .any(|n| n["key"] == "quota-extra-fourth"));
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
    panel.visibility(true).await;
    assert!(panel.footer_empty);
    panel.root().await;
    let mut items = Vec::new();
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
        // reached 和上一次已使用 100% 对应同一胶囊，只更新浮卡。
        if !reached {
            items = panel.items().await;
        }
        let root = panel.root().await;
        assert!(items[0].active);
        assert_eq!(items[0].id, "account");
        assert_eq!(items[0].label, format!("额度 {remaining}%"));
        assert_eq!(items[0].tone.as_deref(), Some(tone));
        assert_eq!(meters(&root)[0]["value_label"], format!("{remaining}%"));
        if remaining <= 20 {
            assert_eq!(panel.badge["tone"], tone);
            assert_eq!(panel.badge["dot"], true);
        }
    }
    panel.finish().await;
}

#[tokio::test]
async fn group_focus_reorders_all_clis_while_keeping_footer_independent() {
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
    let (items, root) = panel.view(true).await;
    assert_eq!(items[0].label, "上下文 12%");
    assert_eq!(
        card_keys(&root),
        ["quota-card-first", "quota-card-second", "quota-card-third"]
    );

    let mut group = json!({"view":"plugin:agent-group","workspace_id":"group-ws","session_id":null,
                         "runner_ids":["third","second","third"]});
    panel.send("app.focus_changed", group.clone()).await;
    let quota = panel.root().await;
    assert_eq!(
        card_keys(&quota),
        ["quota-card-third", "quota-card-second", "quota-card-first"]
    );
    assert!(nodes(&quota, "icon")
        .iter()
        .any(|n| n["name"] == "runner:first"));
    assert_eq!(meters(&quota)[0]["value_label"], "85%");

    panel.action("refresh_accounts", None).await;
    let RpcFrame::Request { id, method, params } = panel.receive_frame().await else {
        panic!("没有刷新额度")
    };
    assert_eq!(method, "core.refresh_account");
    assert_eq!(params, json!({"runner_id":"second"}));
    panel.receive("app.toast").await;
    panel.root().await;
    panel.write(&RpcFrame::ok(id, json!({}))).await;
    panel.root().await;

    group["session_id"] = json!("member");
    panel.send("app.focus_changed", group).await;
    let member = panel.root().await;
    assert_eq!(
        card_keys(&member),
        ["quota-card-second", "quota-card-third", "quota-card-first"]
    );

    panel
        .send(
            "core.session_updated",
            json!({"session":{"id":"session","runner_id":"first",
             "usage":{"context":{"used_tokens":72,"window_tokens":100}}}}),
        )
        .await;
    assert_eq!(panel.items().await[0].label, "上下文 72%");
    panel.send("app.focus_changed", json!({"view":"command","workspace_id":"command-ws","session_id":"session","runner_ids":["third","first"]})).await;
    let cmd = panel.root().await;
    assert_eq!(
        card_keys(&cmd),
        ["quota-card-first", "quota-card-third", "quota-card-second"]
    );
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
    panel.view(true).await;
    panel.visibility(false).await;
    panel
        .send(
            "ui.slot_state",
            json!({"slot":"command_tab","visible":true}),
        )
        .await;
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
    panel
        .send(
            "ui.slot_state",
            json!({"slot":"command_tab","visible":false}),
        )
        .await;
    panel
        .send(
            "core.usage_updated",
            json!({"session_id":"session","usage":{"session_total":{"total_tokens":19}}}),
        )
        .await;
    // 总量变化不改变底栏胶囊，分析页再次打开时应读取最新用量。
    panel
        .send(
            "ui.slot_state",
            json!({"slot":"command_tab","visible":true}),
        )
        .await;
    let latest = tab(panel.receive("ui.render").await);
    assert_eq!(nodes(&latest, "stat")[0]["value"], "7");
    let breakdown = nodes(&latest, "chart")
        .into_iter()
        .find(|n| n["key"] == "analysis-breakdown")
        .unwrap();
    assert!(breakdown["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["color"] == "$accent"));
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
