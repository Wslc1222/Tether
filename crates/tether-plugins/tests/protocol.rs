use serde_json::{json, Value};
use tether_plugins::{PluginToHost, UiNode};

#[test]
fn all_v1_nodes_round_trip_with_stable_wire_names() {
    let text = json!({"kind": "text", "value": "在线"});
    let nodes: [Value; 23] = [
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
        assert!(serde_json::from_value::<PluginToHost>(wire).is_err());
    }
}
