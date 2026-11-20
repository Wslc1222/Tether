use serde_json::{json, Value};
use tether_plugins::UiNode;

#[test]
fn all_twelve_nodes_round_trip_with_stable_wire_names() {
    let text = json!({"kind": "text", "value": "在线", "muted": false});
    let nodes: [Value; 12] = [
        json!({"kind": "row", "children": [text.clone()]}),
        json!({"kind": "column", "children": [text.clone()]}),
        json!({"kind": "card", "title": "状态", "children": [text.clone()]}),
        json!({"kind": "tabs", "tabs": [{"id": "main", "label": "主面板", "children": [text.clone()]}], "active_tab": "main"}),
        text,
        json!({"kind": "badge", "label": "在线", "tone": "success"}),
        json!({"kind": "markdown", "content": "## 状态"}),
        json!({"kind": "table", "columns": ["名称", "数量"], "rows": [["会话", "2"]]}),
        json!({"kind": "log_list", "entries": ["就绪", "已连接"]}),
        json!({"kind": "button", "label": "刷新", "action_id": "refresh"}),
        json!({"kind": "input", "placeholder": "搜索", "action_id": "search", "value": "Tether"}),
        json!({"kind": "select", "action_id": "filter", "options": [{"value": "all", "label": "全部"}], "selected": "all", "placeholder": "筛选"}),
    ];
    for wire in nodes {
        let node: UiNode = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(node).unwrap(), wire);
    }
}

#[test]
fn omitted_legacy_defaults_and_new_optional_fields_are_accepted() {
    let nodes = [
        (
            json!({"kind": "card", "children": []}),
            UiNode::Card {
                title: None,
                children: vec![],
            },
        ),
        (
            json!({"kind": "text", "value": "在线"}),
            UiNode::Text {
                value: "在线".into(),
                muted: false,
            },
        ),
        (
            json!({"kind": "badge", "label": "在线"}),
            UiNode::Badge {
                label: "在线".into(),
                tone: None,
            },
        ),
        (
            json!({"kind": "input", "placeholder": "搜索", "action_id": "search"}),
            UiNode::Input {
                placeholder: "搜索".into(),
                action_id: "search".into(),
                value: String::new(),
            },
        ),
        (
            json!({"kind": "tabs", "tabs": []}),
            UiNode::Tabs {
                tabs: vec![],
                active_tab: None,
            },
        ),
        (
            json!({"kind": "select", "action_id": "filter", "options": []}),
            UiNode::Select {
                action_id: "filter".into(),
                options: vec![],
                selected: None,
                placeholder: None,
            },
        ),
    ];
    for (wire, expected) in nodes {
        assert_eq!(serde_json::from_value::<UiNode>(wire).unwrap(), expected);
    }
}
