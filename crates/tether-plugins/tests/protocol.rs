use serde_json::{json, Value};
use tether_plugins::{RpcError, RpcFrame, RpcId, UiNode};

#[test]
fn all_ui_nodes_round_trip_with_stable_wire_names() {
    let text = json!({"kind": "text", "value": "在线"});
    let nodes = [
        json!({"kind":"list","items":[{"id":"w","title":"工作区","selected":true}]}),
        json!({"kind":"scroll","direction":"vertical","max_height":120.0,"children":[]}),
        json!({"kind":"collapsible","title":"详情","default_open":true,"children":[]}),
        json!({"kind":"textarea","value":"正文","rows":3,"action_id":"edit"}),
        json!({"kind": "row", "children": [text.clone()]}),
        json!({"kind": "column", "children": [text.clone()]}),
        json!({"kind": "grid", "columns": 4, "children": [text.clone()]}),
        json!({"kind": "card", "title": "状态", "children": [text.clone()]}),
        json!({"kind": "section", "title": "状态", "children": [text.clone()]}),
        json!({"kind": "tabs", "tabs": [{"id": "main", "label": "主面板", "children": [text.clone()]}], "active_tab": "main"}),
        json!({"kind": "divider"}),
        json!({"kind": "spacer", "size": "sm"}),
        text,
        json!({"kind": "badge", "label": "在线", "tone": "success", "icon": "check"}),
        json!({"kind": "stat", "label": "用量", "value": "42", "unit": "tokens"}),
        json!({"kind": "progress", "value": 0.42, "value_label": "42%"}),
        json!({"kind": "key_value", "items": [{"key": "状态", "value": "在线", "mono": true}]}),
        json!({"kind": "markdown", "content": "## 状态"}),
        json!({"kind": "code", "content": "fn main() {}", "language": "rust"}),
        json!({"kind": "table", "columns": ["名称", "数量"], "rows": [["会话", "2"]]}),
        json!({"kind": "log_list", "entries": ["就绪", "已连接"]}),
        json!({"kind": "empty_state", "title": "暂无会话"}),
        json!({"kind": "button", "label": "刷新", "action_id": "refresh", "disabled": true, "payload": {"id": "codex"}}),
        json!({"kind": "input", "placeholder": "搜索", "action_id": "search", "value": "Tether"}),
        json!({"kind": "select", "action_id": "filter", "options": [{"value": "all", "label": "全部"}], "selected": "all", "placeholder": "筛选"}),
        json!({"kind": "switch", "label": "启用", "checked": true, "action_id": "toggle"}),
        json!({"kind": "segmented", "options": [{"value": "all", "label": "全部"}], "selected": "all", "action_id": "filter"}),
    ];
    for wire in nodes {
        let node: UiNode = serde_json::from_value(wire.clone()).unwrap();
        let encoded = serde_json::to_value(&node).unwrap();
        for (key, value) in wire.as_object().unwrap() {
            assert_eq!(&encoded[key], value);
        }
        assert_eq!(serde_json::from_value::<UiNode>(encoded).unwrap(), node);
    }
}

#[test]
fn rejects_removed_protocol_shapes_and_invalid_grid_bounds() {
    for wire in [
        json!({"kind":"grid", "columns":0, "children":[]}),
        json!({"kind":"grid", "columns":5, "children":[]}),
        json!({"kind":"text", "value":"在线", "muted":true}),
        json!({"kind":"tree", "children":[]}),
    ] {
        assert!(serde_json::from_value::<UiNode>(wire).is_err());
    }
    for wire in [
        json!({"type":"render_patch", "slot":"right_panel", "key":"x", "node":{"kind":"divider"}}),
        json!({"type":"render", "slot":"left_rail", "root":{"kind":"divider"}}),
    ] {
        assert!(serde_json::from_value::<RpcFrame>(wire).is_err());
    }
}

#[test]
fn patches_only_the_keyed_descendant() {
    let original = json!({"kind":"scroll","children":[{"kind":"tabs","tabs":[{"id":"tab","label":"页","children":[{"kind":"collapsible","title":"表单","children":[{"kind":"list","items":[]},{"kind":"textarea","key":"draft","action_id":"edit","value":"旧值"}]}]}]}]});
    let mut tree: UiNode = serde_json::from_value(original.clone()).unwrap();
    let mut expected = original;
    let edit = &mut expected["children"][0]["tabs"][0]["children"][0]["children"][1];
    edit["value"] = json!("新值");
    let replacement: UiNode = serde_json::from_value(edit.clone()).unwrap();
    assert!(!tree.patch_by_key("missing", replacement.clone()));
    assert!(tree.patch_by_key("draft", replacement));
    assert_eq!(tree, serde_json::from_value::<UiNode>(expected).unwrap());
}

#[test]
fn schemas_validate_bundled_manifests_and_wire_frames() {
    let manifest_schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-manifest-v3.schema.json"
    ))
    .unwrap();
    let manifests = jsonschema::draft202012::new(&manifest_schema).unwrap();
    for source in [
        include_str!("../../../plugins/hello-status/plugin.toml"),
        include_str!("../../../plugins/usage-panel/plugin.toml"),
    ] {
        let mut manifest: Value = toml::from_str(source).unwrap();
        manifests.validate(&manifest).unwrap();
        manifest["permissions"] = json!([]);
        assert!(!manifests.is_valid(&manifest));
    }
    let schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    for frame in [
        RpcFrame::request("7", "core.list_sessions", json!({})),
        RpcFrame::ok(RpcId::Number(7), json!({"topics":["sessions"]})),
        RpcFrame::err(RpcId::String("7".into()), RpcError::not_found("未知方法")),
        RpcFrame::event(
            "ui.render",
            json!({"slot":"left_sidebar","root":{"kind":"list","items":[{"id":"s","title":"会话"}]}}),
        ),
    ] {
        let encoded = serde_json::to_value(frame).unwrap();
        frames.validate(&encoded).unwrap();
        let decoded: RpcFrame = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), encoded);
    }
    let init = RpcFrame::event(
        "host.init",
        json!({
            "protocol_version":3,"host_version":"0.1.0","plugin_id":"usage-panel","settings":{},
            "data_dir":"/tmp","cache_dir":"/tmp","app":{"theme":"dark"},
            "snapshot":{"workspaces":[],"sessions":[],"accounts":[],"runners":[]}
        }),
    );
    frames
        .validate(&serde_json::to_value(&init).unwrap())
        .unwrap();
    let mut child = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/usage-panel/main.py"
        ))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", serde_json::to_string(&init).unwrap()).unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let mut events = Vec::new();
    for line in output
        .stdout
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
    {
        let wire: Value = serde_json::from_slice(line).unwrap();
        frames.validate(&wire).unwrap();
        let RpcFrame::Event { event, .. } = serde_json::from_value(wire).unwrap() else {
            panic!("期望插件事件")
        };
        events.push(event);
    }
    assert_eq!(events, ["ui.set_status_items", "ui.render", "ui.render"]);
    for invalid in [
        json!({"type":"init"}),
        json!({"method":"core.list_sessions"}),
        json!({"id":true,"ok":true}),
        json!({"event":"ui.render","params":{"slot":"left_sidebar","root":{"kind":"textarea"}}}),
    ] {
        assert!(!frames.is_valid(&invalid), "{invalid}");
    }
}
