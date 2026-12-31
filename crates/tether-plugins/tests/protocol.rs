use serde_json::{json, Value};
use tether_plugins::{
    MainLayout, ModalSize, PluginAppState, PluginManifest, PluginMotionMode, RightPanelMode,
    RpcError, RpcFrame, RpcId, SetModalParams, SetRightPanelParams, UiNode,
};

#[test]
fn all_ui_nodes_round_trip_with_stable_wire_names() {
    let text = json!({"kind": "text", "value": "在线", "shimmer": true});
    let nodes = [
        json!({"kind":"box","direction":"row","surface":"lane","padding":"md","padding_x":"lg","padding_y":"xs","gap":"sm","radius":"lg","border":true,"justify":"between","align":"center","grow":true,"enter":"slide_up","visible":false,"children":[text.clone()]}),
        json!({"kind":"alert","title":"提醒","message":"连接正常","tone":"info","banner":false,"enter":"fade","visible":true}),
        json!({"kind":"checkbox","label":"已完成","checked":true,"action_id":"check"}),
        json!({"kind":"avatar","name":"Dot","size":"sm"}),
        json!({"kind":"spinner","label":"加载中","tone":"info","size":"sm"}),
        json!({"kind":"skeleton","key":"placeholder","width":128.0,"height":12.0,"radius":6.0,"lines":2,"secondary":true}),
        json!({"kind":"kbd","keys":"⌘K"}),
        json!({"kind":"dot","tone":"success","size":7.0,"pulse":true}),
        json!({"kind":"icon","name":"layers","tone":"accent","size":14.0}),
        json!({"kind":"link","label":"打开会话","action_id":"open","tone":"accent"}),
        json!({"kind":"list","items":[{"id":"w","title":"工作区","selected":true}]}),
        json!({"kind":"scroll","direction":"vertical","max_height":120.0,"children":[]}),
        json!({"kind":"collapsible","title":"详情","default_open":true,"children":[]}),
        json!({"kind":"textarea","value":"正文","rows":3,"action_id":"edit"}),
        json!({"kind": "row", "children": [text.clone()]}),
        json!({"kind": "column", "children": [text.clone()]}),
        json!({"kind": "grid", "columns": 4, "children": [text.clone()]}),
        json!({"kind": "card", "title": "状态", "enter":"none", "visible":false, "children": [text.clone()]}),
        json!({"kind": "section", "title": "状态", "enter":"fade", "visible":true, "children": [text.clone()]}),
        json!({"kind": "tabs", "tabs": [{"id": "main", "label": "主面板", "children": [text.clone()]}], "active_tab": "main"}),
        json!({"kind": "context_actions", "key": "tools"}),
        json!({"kind": "divider"}),
        json!({"kind": "divider", "orientation": "vertical"}),
        json!({"kind": "spacer", "size": "sm"}),
        text,
        json!({"kind": "badge", "label": "在线", "tone": "success", "icon": "check", "pulse":true}),
        json!({"kind": "stat", "label": "用量", "value": "42", "unit": "tokens"}),
        json!({"kind": "progress", "value": 0.42, "value_label": "42%"}),
        json!({"kind": "progress", "value": 0.42, "variant":"circle"}),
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
        json!({"kind":"model_picker","key":"picker","action_id":"pick","runner_id":"demo","model":"m","thinking_level":"high","service_tier":"priority","allow_runner_switch":false,"allow_default":true,"disabled":true,"full_width":true,"placeholder":"选择模型","payload":{"member_id":"42"}}),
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
fn progress_style_matches_the_wire_schema() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let frame = |node: &Value| json!({"event":"ui.render","params":{"slot":"popover","root":node}});
    let ring = json!({
        "kind":"progress", "variant":"circle", "label":"本周", "value":0.95, "value_label":"95%",
        "tone":"neutral", "color":"#D9775a", "caption":"3小时后重置", "tooltip":"本周剩余 95%", "size":"sm"
    });
    for node in [
        ring.clone(),
        json!({"kind":"progress","size":"md","tone":"neutral"}),
        json!({"kind":"progress","variant":"circle","value_label":"等待"}),
    ] {
        validator.validate(&frame(&node)).unwrap();
        let parsed: UiNode = serde_json::from_value(node.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), node);
    }
    for value in [json!(-0.01), json!(1.01)] {
        let node = json!({"kind":"progress", "value": value});
        assert!(!validator.is_valid(&frame(&node)));
        assert!(serde_json::from_value::<UiNode>(node).is_err());
    }
    // json! 会把非有限值转成 null，直接验证原始输入。
    assert!(serde_json::from_str::<UiNode>(r#"{"kind":"progress","value":NaN}"#).is_err());
    for (field, value) in [
        ("color", "123456"),
        ("color", "#abc"),
        ("color", "#12345678"),
        ("color", "#GG1122"),
        ("color", "#+12345"),
        ("color", "#123456\n"),
        ("size", "xl"),
        ("size", ""),
        ("unknown", "x"),
    ] {
        let mut node = ring.clone();
        node[field] = json!(value);
        assert!(!validator.is_valid(&frame(&node)), "{node}");
        assert!(serde_json::from_value::<UiNode>(node).is_err());
    }
}

#[test]
fn tab_strip_is_a_patchable_leaf_with_validated_actions_and_items() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let frame = |node: &Value| {
        json!({"event":"ui.render_patch","params":{
            "slot":"main_header","key":"docs","node":node
        }})
    };
    let empty = json!({"kind":"tab_strip","key":"docs","items":[],"select_action_id":"select"});
    let wire = json!({
        "kind":"tab_strip","key":"docs","active_id":"a","grow":true,"tab_max_width":200.0,
        "select_action_id":"select","rename_action_id":"rename","close_action_id":"close",
        "add_action_id":"add","add_tooltip":"新文档","add_payload":[1],
        "items":[{"id":"a","label":"文档","icon":"file-text","tooltip":"文档 A",
            "dot_tone":"info","dot_pulse":true,"badge":"1","badge_tone":"danger",
            "closable":true,"close_icon":"archive","close_tooltip":"归档","payload":{"folder":2}}]
    });
    let mut root: UiNode =
        serde_json::from_value(json!({"kind":"row","children":[empty]})).unwrap();
    for node in [&wire, &empty] {
        validator.validate(&frame(node)).unwrap();
        let strip: UiNode = serde_json::from_value(node.clone()).unwrap();
        assert_eq!(strip.key(), Some("docs"));
        assert_eq!(serde_json::to_value(&strip).unwrap(), *node);
        assert!(root.patch_by_key("docs", strip));
        let mut count = 0;
        root.visit(&mut |_| count += 1);
        assert_eq!(count, 2);
        assert_eq!(serde_json::to_value(&root).unwrap()["children"][0], *node);
    }
    for (field, value) in [
        ("items", json!([{"id":"","label":"空"}])),
        (
            "items",
            json!([{"id":"a","label":"一","dot_tone":"unknown"}]),
        ),
        ("items", json!([{"id":"a","label":"一","x":1}])),
        (
            "items",
            json!([{"id":"a","label":"一"},{"id":"a","label":"一"}]),
        ),
        ("select_action_id", json!("")),
        ("rename_action_id", json!(" ")),
        ("tab_max_width", json!(79)),
        ("tab_max_width", json!(481)),
        ("unexpected", json!(true)),
    ] {
        let mut invalid = wire.clone();
        invalid[field] = value;
        assert!(!validator.is_valid(&frame(&invalid)), "{invalid}");
        assert!(serde_json::from_value::<UiNode>(invalid).is_err());
    }
    let mut duplicate = wire;
    duplicate["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"a","label":"二"}));
    assert!(serde_json::from_value::<UiNode>(duplicate).is_err());
}

#[test]
fn legacy_v3_app_frames_keep_the_strict_four_field_shape() {
    let old_schema = json!({
        "type":"object",
        "properties":{
            "theme":{"enum":["light","dark"]},
            "active_view":{"type":["string","null"]},
            "active_session_id":{"type":["string","null"]},
            "active_workspace_id":{"type":["string","null"]}
        },
        "required":["theme"],
        "additionalProperties":false
    });
    let old_validator = jsonschema::draft202012::new(&old_schema).unwrap();
    let new_schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let new_validator = jsonschema::draft202012::new(&new_schema).unwrap();
    let app = json!({
        "theme":"dark","active_view":"command",
        "active_session_id":"session","active_workspace_id":"workspace"
    });
    let app = serde_json::to_value(serde_json::from_value::<PluginAppState>(app).unwrap()).unwrap();
    for frame in [
        RpcFrame::event(
            "host.init",
            json!({
                "protocol_version":3,"plugin_id":"strict","host_version":"test",
                "data_dir":"test","cache_dir":"test","settings":{},
                "app":app,"snapshot":{"sessions":[],"runners":[],"accounts":[],"workspaces":[],"workspace_groups":[]}
            }),
        ),
        RpcFrame::event("app.changed", json!({"app":app})),
    ] {
        let mut frame = serde_json::to_value(frame).unwrap();
        assert!(old_validator.is_valid(&frame["params"]["app"]));
        assert!(new_validator.is_valid(&frame), "{frame}");
        for field in [
            "motion_mode",
            "reduce_motion",
            "theme_preference",
            "accent_hex",
            "tokens",
        ] {
            assert!(frame["params"]["app"].get(field).is_none());
            frame["params"]["app"][field] = json!(PluginMotionMode::Crisp);
            assert!(!old_validator.is_valid(&frame["params"]["app"]));
            assert!(!new_validator.is_valid(&frame));
            frame["params"]["app"]
                .as_object_mut()
                .unwrap()
                .remove(field);
        }
    }
}

#[test]
fn motion_state_schema_requires_the_mode_and_flag_to_agree() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    let app_state = jsonschema::draft202012::new(&json!({
        "$defs": schema["$defs"],
        "$ref": "#/$defs/AppStateResult"
    }))
    .unwrap();
    for (mode, reduced, valid) in [
        ("crisp", true, true),
        ("lively", false, true),
        ("crisp", false, false),
        ("lively", true, false),
    ] {
        let event = json!({
            "event": "app.motion_changed",
            "params": {"motion_mode": mode, "reduce_motion": reduced}
        });
        let result = json!({
            "theme": "dark", "motion_mode": mode, "reduce_motion": reduced,
            "right_panel": {"open": false, "mode": "docked", "plugin_id": null},
            "popover": null, "modal": null
        });
        assert_eq!(frames.is_valid(&event), valid, "{event}");
        assert_eq!(app_state.is_valid(&result), valid, "{result}");
    }
}

#[test]
fn motion_node_boundaries_are_rejected_by_the_schema_and_deserializer() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    for node in [
        json!({"kind":"skeleton","lines":0}),
        json!({"kind":"skeleton","lines":256}),
        json!({"kind":"box","enter":"zoom","children":[]}),
        json!({"kind":"card","enter":"zoom","children":[]}),
        json!({"kind":"section","enter":"zoom","title":"组","children":[]}),
        json!({"kind":"alert","enter":"zoom","message":"消息"}),
        json!({"kind":"progress","variant":"spin"}),
    ] {
        assert!(
            serde_json::from_value::<UiNode>(node.clone()).is_err(),
            "{node}"
        );
        assert!(
            !validator.is_valid(&json!({"id":1,"method":"ui.render","params":{
                "slot":"main_view","root":node
            }}))
        );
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
    let original = json!({"kind":"scroll","children":[{"kind":"tabs","tabs":[{"id":"tab","label":"页","children":[{"kind":"collapsible","title":"表单","children":[{"kind":"list","items":[]},{"kind":"model_picker","key":"picker","action_id":"pick","service_tier":"priority"}]}]}]}]});
    let mut tree: UiNode = serde_json::from_value(original.clone()).unwrap();
    let mut expected = original;
    let edit = &mut expected["children"][0]["tabs"][0]["children"][0]["children"][1];
    edit["service_tier"] = json!("default");
    let replacement: UiNode = serde_json::from_value(edit.clone()).unwrap();
    assert!(!tree.patch_by_key("missing", replacement.clone()));
    assert!(tree.patch_by_key("picker", replacement));
    assert_eq!(tree, serde_json::from_value::<UiNode>(expected).unwrap());
}

#[test]
fn legacy_bot_inputs_serialize_with_canonical_names() {
    let manifest: PluginManifest = serde_json::from_value(json!({
        "protocol_version":3, "id":"demo", "name":"示例","version":"1","entry":"demo",
        "brains":[{"id":"sample","display_name":"示例"}],
        "mcp":{"targets":["brains","runners"]},
        "settings":[{"kind":"brain","key":"target","label":"目标"}]
    }))
    .unwrap();
    let value = serde_json::to_value(manifest).unwrap();
    assert_eq!(value["bots"][0]["id"], "sample");
    assert!(value.get("brains").is_none());
    assert_eq!(value["mcp"]["targets"], json!(["bots", "runners"]));
    assert_eq!(value["settings"][0]["kind"], "bot");
    let tone: tether_plugins::ui::ChatMessageTone = serde_json::from_value(json!("brain")).unwrap();
    assert_eq!(tone.as_str(), "bot");
}

#[test]
fn schemas_validate_bundled_manifests_and_wire_frames() {
    let manifest_schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-manifest-v3.schema.json"
    ))
    .unwrap();
    let manifests = jsonschema::draft202012::new(&manifest_schema).unwrap();
    let plugins = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let manifest_paths = std::fs::read_dir(plugins)
        .unwrap()
        .map(|entry| entry.unwrap().path().join("plugin.toml"))
        .filter(|path| path.is_file())
        .collect::<Vec<_>>();
    assert!(!manifest_paths.is_empty(), "未找到随仓库分发的插件清单");
    for path in manifest_paths {
        let source = std::fs::read_to_string(&path).unwrap();
        let mut manifest: Value = toml::from_str(&source)
            .unwrap_or_else(|error| panic!("{} 无法解析：{error}", path.display()));
        manifests
            .validate(&manifest)
            .unwrap_or_else(|error| panic!("{} 不符合清单 Schema：{error}", path.display()));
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
        RpcFrame::request("list", "bots.list", json!({})),
        RpcFrame::request("connect", "bots.connect", json!({"bot_id":"dot"})),
        RpcFrame::request(
            "configure",
            "bots.set_config",
            json!({"bot_id":"dot","values":{"local_port":42,"web_url":null}}),
        ),
        RpcFrame::event(
            "bots.status_changed",
            json!({"status":{"bot_id":"dot","display_name":"OpenAI Dot","state":"connected"}}),
        ),
        RpcFrame::event(
            "bots.mcp_audit",
            json!({"audit":{"bot_id":"dot","tool_name":"list_sessions","ok":true,"summary":"完成","timestamp_ms":10}}),
        ),
        RpcFrame::request(
            "8",
            "core.list_session_changes",
            json!({"cursor": 0, "limit": 20, "workspace_id": "ws-1"}),
        ),
        RpcFrame::request("9", "core.list_session_changes", json!(null)),
        RpcFrame::request(
            "managed",
            "core.list_sessions",
            json!({"scope":"plugin","owner_plugin":"owner"}),
        ),
        RpcFrame::request(
            "tool",
            "mcp.call_tool",
            json!({"caller_target":"runners","caller":"bot","tool_name":"test","call_id":"x","arguments":{}}),
        ),
        RpcFrame::request(
            "read",
            "mcp.read_resource",
            json!({"caller_target":"bots","caller":"agent","uri":"demo://status"}),
        ),
        RpcFrame::request(
            "create-session",
            "core.create_session",
            json!({"workspace_id":"w","runner_id":"r","title":"会话","managed":true,"permission_mode":"full_access"}),
        ),
        RpcFrame::request(
            "reset-permission",
            "core.update_session",
            json!({"session_id":"s","permission_mode":null}),
        ),
        RpcFrame::request(
            "global-permission",
            "core.set_permission_mode",
            json!({"mode":"full_access"}),
        ),
        RpcFrame::request(
            "clear-turn-unread",
            "core.update_session",
            json!({"session_id":"s","unread":false,"unread_request_id":"req-A"}),
        ),
        RpcFrame::event(
            "core.permission_mode_updated",
            json!({"mode":"full_access"}),
        ),
        RpcFrame::request(
            "legacy-events",
            "core.list_session_events",
            json!({"session_id":"s"}),
        ),
        RpcFrame::request(
            "paged-events",
            "core.list_session_events",
            json!({"session_id":"s","before_id":"e","limit":500}),
        ),
        RpcFrame::request(
            "turn",
            "core.send_prompt",
            json!({"session_id":"s","prompt":"开始","thinking_level":"high","service_tier":"priority"}),
        ),
        RpcFrame::request(
            "follow-up",
            "core.submit_follow_up",
            json!({"session_id":"s","prompt":"继续","mode":"steer","thinking_level":null,"service_tier":"default"}),
        ),
        RpcFrame::event(
            "core.queue_updated",
            json!({"session_id":"s","queued":[
                {"id":"q1","session_id":"s","sender":"plugin:group","text":"分析","thinking_level":"high","service_tier":"default"},
                {"id":"q2","session_id":"s","sender":"plugin:group","text":"整理"}
            ]}),
        ),
        RpcFrame::event(
            "runner.turn_event",
            json!({"runner_id":"r","session_id":"s","request_id":"t","event":{"type":"resolved_options","service_tier":"priority"}}),
        ),
        RpcFrame::event(
            "runner.run_turn",
            json!({"runner_id":"r","request":{
                "session_id":"s","request_id":"t","workspace_path":"/work","access_mode":"read_only",
                "permission_mode":"full_access","prompt":"开始"
            }}),
        ),
        RpcFrame::event(
            "core.session_updated",
            json!({"session":{
                "id":"s","title":"会话","workspace_id":"w","runner_id":"r","origin":{"type":"bot","bot_id":"dot"},
                "has_bot_prompt":true,"status":"idle","unread":false,"created_at_ms":0,"updated_at_ms":0,
                "permission_mode":"full_access"
            }}),
        ),
        RpcFrame::event(
            "ui.render",
            json!({"slot":"right_panel","root":{"kind":"model_picker","action_id":"pick","service_tier":"priority"}}),
        ),
        RpcFrame::ok(RpcId::Number(7), json!({"topics":["sessions"]})),
        RpcFrame::err(RpcId::String("7".into()), RpcError::not_found("未知方法")),
        RpcFrame::event(
            "ui.render",
            json!({"slot":"left_sidebar","root":{"kind":"list","items":[{"id":"s","title":"会话"}]}}),
        ),
        RpcFrame::event(
            "ui.render",
            json!({"slot":"main_view","root":{"kind":"avatar","name":"成员","overlap":true}}),
        ),
        RpcFrame::request(
            "tag",
            "ui.set_session_tags",
            json!({"tags":[{"session_id":"s","item":{
                "id":"group","label":"群聊","icon":"message-square-code","tone":"info",
                "tooltip":"群聊来源","action_id":"open","payload":{"group_id":"g"}
            }}]}),
        ),
        RpcFrame::request(
            "8",
            "ui.open_file",
            json!({"handler_id":"markdown","path":"/tmp/说明.md","anchor":"L10-L20"}),
        ),
        RpcFrame::request(
            "9",
            "core.move_workspace",
            json!({"workspace_id":"w","group_id":null,"before_workspace_id":"w2"}),
        ),
        RpcFrame::request(
            "10",
            "runner.list_commands",
            json!({"runner_id":"native","workspace_path":"/tmp/work","external_session_id":null}),
        ),
        RpcFrame::request("11", "app.locate_active_session", json!({})),
    ] {
        let encoded = serde_json::to_value(frame).unwrap();
        frames.validate(&encoded).unwrap();
        let decoded: RpcFrame = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), encoded);
    }
    assert!(!frames.is_valid(&json!({"id":1,"method":"bots.connect","params":{}})));
    for status in [
        json!({"display_name":"OpenAI Dot","state":"connected"}),
        json!({"bot_id":"dot","state":"connected"}),
    ] {
        assert!(
            !frames.is_valid(&json!({"event":"bots.status_changed","params":{"status":status}}))
        );
    }
    let init = RpcFrame::event(
        "host.init",
        json!({
            "protocol_version":3,"host_version":"0.1.0","plugin_id":"usage-panel","settings":{},
            "data_dir":"/tmp","cache_dir":"/tmp","app":{"theme":"dark"},
            "snapshot":{
                "workspaces":[{"id":"w","name":"项目","path":"/tmp/work","access_mode":"read_only","group_id":"g","sort_order":0}],
                "workspace_groups":[{"id":"g","name":"工作","sort_order":0}],
                "sessions":[],"accounts":[],"runners":[]
            }
        }),
    );
    frames
        .validate(&serde_json::to_value(&init).unwrap())
        .unwrap();
    assert!(!frames.is_valid(&json!({
        "id":12,"method":"ui.open_file","params":{"handler_id":"markdown","path":"relative.md"}
    })));
    assert!(!frames.is_valid(&json!({
        "id":13,"method":"core.reorder_workspaces","params":{"workspace_ids":["w","w"]}
    })));
    let mut extensions = json!({
        "protocol_version":3,"id":"extension","name":"扩展","version":"1.0.0","entry":"python3 main.py",
        "runners":[{"id":"runner","supports_commands":true,"model_display_names":{"m":"模型"},
            "model_service_tiers":{"m":[{"id":"default","label":"标准"}]},
            "model_default_service_tiers":{"m":"default"},"commands":[
            {"name":"code-review","description":"审查","source":"测试","kind":"skill"}
        ]}],
        "file_handlers":[{"id":"markdown","label":"预览 Markdown","extensions":["md","trace.json"]}]
    });
    manifests.validate(&extensions).unwrap();
    extensions["file_handlers"][0]["extensions"] = json!(["*"]);
    manifests.validate(&extensions).unwrap();
    extensions["file_handlers"][0]["extensions"] = json!(["*", "*"]);
    assert!(!manifests.is_valid(&extensions));
    for method in ["webview.grant_file_url", "app.quick_look"] {
        frames
            .validate(&json!({"id":1,"method":method,"params":{"path":"/tmp/test.pdf"}}))
            .unwrap();
        for params in [
            json!({"path":"relative"}),
            json!({"path":"/tmp/test.pdf","extra":1}),
            json!({"path":null}),
            json!({}),
            json!(["/tmp/test.pdf"]),
        ] {
            assert!(!frames.is_valid(&json!({"id":1,"method":method,"params":params})));
        }
    }
    frames
        .validate(&json!({"id":1,"method":"webview.revoke_file_url","params":{}}))
        .unwrap();
    for params in [
        json!({"url":null}),
        json!({"all":true}),
        json!({"url":""}),
        json!({"url":"https://example.com"}),
        json!([]),
    ] {
        assert!(
            !frames.is_valid(&json!({"id":1,"method":"webview.revoke_file_url","params":params}))
        );
    }
    frames.validate(&json!({"id":1,"method":"webview.revoke_file_url","params":{"url":"tether-plugin://files/_file/test"}})).unwrap();
    extensions["file_handlers"][0]["extensions"] = json!([".md"]);
    assert!(!manifests.is_valid(&extensions));
    let mut child = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/usage-panel/main.py"
        ))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::{BufRead, BufReader, Write};
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", serde_json::to_string(&init).unwrap()).unwrap();
        let request: Value = serde_json::from_str(&output.next().unwrap().unwrap()).unwrap();
        frames.validate(&request).unwrap();
        let RpcFrame::Request { id, method, params } = serde_json::from_value(request).unwrap()
        else {
            panic!("期望用量面板查询初始业务焦点")
        };
        assert_eq!(method, "app.get_focus_context");
        assert_eq!(params, json!({}));
        let focus = json!({"view":"command","workspace_id":"w","session_id":null,"runner_ids":[]});
        writeln!(
            stdin,
            "{}",
            serde_json::to_string(&RpcFrame::ok(id, focus)).unwrap()
        )
        .unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"event":"ui.slot_state","params":{"slot":"popover","visible":true}})
        )
        .unwrap();
    }
    let mut events = Vec::new();
    for line in output {
        let wire: Value = serde_json::from_str(&line.unwrap()).unwrap();
        frames.validate(&wire).unwrap();
        let RpcFrame::Event { event, .. } = serde_json::from_value(wire).unwrap() else {
            panic!("期望插件事件")
        };
        events.push(event);
    }
    assert!(child.wait().unwrap().success());
    // 此处没有活跃会话，空底栏只发布一次，浮卡可见时仅补发视图。
    assert_eq!(events, ["ui.set_status_items", "ui.render"]);
    for invalid in [
        json!({"type":"init"}),
        json!({"method":"core.list_sessions"}),
        json!({"id":true,"ok":true}),
        json!({"event":"ui.render","params":{"slot":"left_sidebar","root":{"kind":"textarea"}}}),
        json!({"id":"scope","method":"core.list_sessions","params":{"scope":"main","owner_plugin":"x"}}),
        json!({"id":"scope","method":"core.list_session_changes","params":{"scope":"other"}}),
        json!({"id":"tool","method":"mcp.read_resource","params":{"caller":"x","caller_target":"other","uri":"test://status"}}),
        json!({"id":"10","method":"core.list_session_changes","params":{"limit":0}}),
        json!({"id":"events","method":"core.list_session_events","params":{"session_id":"s","before_id":42}}),
        json!({"id":"events","method":"core.list_session_events","params":{"session_id":"s","limit":-1}}),
        json!({"id":"turn","method":"core.send_prompt","params":{"session_id":"s","prompt":"开始","thinking_level":3}}),
        json!({"id":"turn","method":"core.send_prompt","params":{"session_id":"s","prompt":"开始","service_tier":3}}),
        json!({"id":"permission","method":"core.update_session","params":{"session_id":"s","permission_mode":""}}),
        json!({"id":"unread","method":"core.update_session","params":{"session_id":"s","unread":false,"unread_request_id":42}}),
        json!({"event":"core.permission_mode_updated","params":{"mode":"workspace_write"}}),
        json!({"event":"ui.render","params":{"slot":"right_panel","root":{"kind":"model_picker","service_tier":"priority"}}}),
        json!({"id":"follow-up","method":"core.submit_follow_up","params":{"session_id":"s","prompt":"继续","thinking_level":false}}),
        json!({"event":"core.queue_updated","params":{"session_id":"s","queued":[
            {"id":"q","session_id":"s","sender":"plugin:group","text":"分析","thinking_level":[]}
        ]}}),
    ] {
        assert!(!frames.is_valid(&invalid), "{invalid}");
    }
}

#[test]
fn surface_headers_default_to_visible_and_accept_only_booleans() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-manifest-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let mut manifest = json!({
        "protocol_version":3, "id":"card", "name":"卡片", "version":"1.0.0", "entry":"python3 main.py",
        "slots":["popover","right_panel"],
        "entries":{"header_actions":[{"id":"show","mode":"popover","icon":"list","label":"显示"}]}
    });
    for (header, expected) in [(None, true), (Some(false), false), (Some(true), true)] {
        if let Some(header) = header {
            manifest["popover_header"] = json!(header);
            manifest["panel_header"] = json!(header);
        }
        validator.validate(&manifest).unwrap();
        let parsed: PluginManifest = serde_json::from_value(manifest.clone()).unwrap();
        assert_eq!(parsed.popover_header, expected);
        assert_eq!(parsed.panel_header, expected);
    }
    for field in ["popover_header", "panel_header"] {
        let mut invalid = manifest.clone();
        invalid[field] = json!("false");
        assert!(!validator.is_valid(&invalid));
        assert!(serde_json::from_value::<PluginManifest>(invalid).is_err());
    }
}

#[test]
fn manifest_schema_validates_main_layout_for_main_view() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-manifest-v3.schema.json"
    ))
    .unwrap();
    let manifests = jsonschema::draft202012::new(&schema).unwrap();
    let mut manifest = json!({
        "protocol_version":3, "id":"layout", "name":"布局", "version":"1.0.0", "entry":"python3 main.py",
        "slots":["main_view", "right_panel"],
        "entries":{"rail":{"icon":"list", "label":"布局", "target":"main_view"}}
    });
    for (layout, effective) in [
        (None, MainLayout::Scroll),
        (Some("scroll"), MainLayout::Scroll),
        (Some("fixed"), MainLayout::Fixed),
    ] {
        if let Some(layout) = layout {
            manifest["entries"]["rail"]["main_layout"] = json!(layout);
        }
        manifests.validate(&manifest).unwrap();
        let parsed: PluginManifest = serde_json::from_value(manifest.clone()).unwrap();
        assert_eq!(
            parsed.entries.rail.unwrap().effective_main_layout(),
            effective
        );
    }
    manifest["entries"]["rail"]["target"] = json!("right_panel");
    assert!(!manifests.is_valid(&manifest));

    manifest["entries"]["rail"]["target"] = json!("main_view");
    manifest["entries"]["rail"]["main_layout"] = json!("floating");
    assert!(!manifests.is_valid(&manifest));
    assert!(serde_json::from_value::<PluginManifest>(manifest).is_err());
}

#[test]
fn manifest_schema_only_allows_hide_host_header_for_main_view() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-manifest-v3.schema.json"
    ))
    .unwrap();
    let manifests = jsonschema::draft202012::new(&schema).unwrap();
    let right_panel = json!({
        "protocol_version":3, "id":"header", "name":"顶栏", "version":"1.0.0", "entry":"python3 main.py",
        "slots":["main_view", "right_panel"],
        "entries":{"rail":{"icon":"list", "label":"顶栏", "target":"right_panel"}}
    });
    manifests.validate(&right_panel).unwrap();
    for hide_header in [None, Some(false), Some(true)] {
        let mut manifest = right_panel.clone();
        if let Some(hide_header) = hide_header {
            manifest["entries"]["rail"]["hide_host_header"] = json!(hide_header);
            assert!(!manifests.is_valid(&manifest), "{manifest}");
        }
        manifest["entries"]["rail"]["target"] = json!("main_view");
        manifests.validate(&manifest).unwrap();
        let parsed: PluginManifest = serde_json::from_value(manifest).unwrap();
        assert_eq!(
            parsed.entries.rail.unwrap().hides_host_header(),
            hide_header == Some(true)
        );
    }
}

#[test]
fn main_header_manifest_requires_main_view_rail_and_allows_hybrid_webview() {
    use std::{fs, sync::Arc};
    use tether_core::{SqliteStore, TetherRuntime};
    use tether_plugins::{
        settings::{MemorySecretStore, PluginSettingsStore},
        PluginHost, PluginSlot,
    };

    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-manifest-v3.schema.json"
    ))
    .unwrap();
    let manifests = jsonschema::draft202012::new(&schema).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("header");
    fs::create_dir(&plugin).unwrap();
    fs::write(plugin.join("index.html"), "<title>顶栏</title>").unwrap();
    let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
    let base = json!({
        "protocol_version":3, "id":"header", "name":"顶栏", "version":"1",
        "entry":"python3 main.py", "slots":["main_view", "main_header"],
        "entries":{"rail":{"icon":"list","label":"顶栏","target":"main_view",
            "main_layout":"fixed","hide_host_header":true}}
    });
    let mut tools = base.clone();
    tools["slots"] = json!([
        "main_view",
        "header_tools",
        "popover",
        "right_panel",
        "command_tab"
    ]);
    tools["entries"]["header_actions"] = json!([{
        "id":"members","mode":"popover","label":"成员","icon":"list",
        "scope":"view_local","views":["plugin:header"],"surfaces":["card","panel","tab"]
    }]);
    let mut modal = tools.clone();
    modal["slots"] = json!(["main_view", "popover", "right_panel", "modal"]);
    modal["entries"]["header_actions"][0]["fullscreen_mode"] = json!("modal_full");
    modal["entries"]["header_actions"][0]["auto_dock"] = json!(false);
    let mut no_scope = modal.clone();
    no_scope["entries"]["header_actions"][0]
        .as_object_mut()
        .unwrap()
        .remove("scope");
    let mut no_tab = modal.clone();
    no_tab["entries"]["header_actions"][0]["surfaces"] = json!(["card"]);
    let mut no_modal = modal.clone();
    no_modal["slots"] = tools["slots"].clone();
    let mut bad_dock = modal.clone();
    bad_dock["entries"]["header_actions"][0]["auto_dock"] = json!("false");
    let mut mixed = modal.clone();
    mixed["entries"]["header_actions"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id":"aux","mode":"action","label":"辅助","icon":"list","surfaces":["tab"]
        }));
    let mut both = mixed.clone();
    both["slots"]
        .as_array_mut()
        .unwrap()
        .push(json!("command_tab"));
    let mut missing_header_owner = tools.clone();
    missing_header_owner["slots"] = json!(["header_tools"]);
    missing_header_owner
        .as_object_mut()
        .unwrap()
        .remove("entries");
    let mut no_main = tools.clone();
    no_main["slots"] = json!(["popover", "right_panel", "command_tab"]);
    no_main["entries"].as_object_mut().unwrap().remove("rail");
    let mut missing_slot = tools.clone();
    missing_slot["slots"] = json!(["main_view", "popover", "header_tools", "right_panel"]);
    let mut invalid_scope = tools.clone();
    invalid_scope["entries"]["header_actions"][0]["scope"] = json!("global");
    let mut duplicate = tools.clone();
    duplicate["entries"]["header_actions"][0]["surfaces"] = json!(["card", "card"]);
    let mut empty = tools.clone();
    empty["entries"]["header_actions"][0]["surfaces"] = json!([]);
    let mut missing_view = base.clone();
    missing_view["slots"] = json!(["main_header"]);
    let mut missing_rail = base.clone();
    missing_rail.as_object_mut().unwrap().remove("entries");
    let mut wrong_target = base.clone();
    wrong_target["slots"] = json!(["main_view", "main_header", "right_panel"]);
    wrong_target["entries"]["rail"] = json!({"icon":"list","label":"顶栏","target":"right_panel"});
    let mut hybrid = base.clone();
    hybrid["webview"] = json!({"entry":"index.html"});
    let mut frontend = hybrid.clone();
    frontend.as_object_mut().unwrap().remove("entry");
    let mut frontend_main_only = frontend.clone();
    frontend_main_only["slots"] = json!(["main_view"]);
    for (manifest, valid) in [
        (base, true),
        (tools, true),
        (modal, true),
        (both, true),
        (mixed, false),
        (no_scope, false),
        (no_tab, false),
        (no_modal, false),
        (bad_dock, false),
        (no_main, false),
        (missing_header_owner, false),
        (missing_slot, false),
        (invalid_scope, false),
        (duplicate, false),
        (empty, false),
        (missing_view, false),
        (missing_rail, false),
        (wrong_target, false),
        (hybrid, true),
        (frontend, false),
        (frontend_main_only, true),
    ] {
        assert_eq!(manifests.is_valid(&manifest), valid, "{manifest}");
        fs::write(
            plugin.join("plugin.toml"),
            toml::to_string(&manifest).unwrap(),
        )
        .unwrap();
        let host = PluginHost::discover_in_with_settings(
            runtime.clone(),
            [dir.path()],
            PluginSettingsStore::new(
                dir.path().join("settings.json"),
                Arc::new(MemorySecretStore::default()),
            ),
        );
        assert_eq!(host.discovery_issues().is_empty(), valid, "{manifest}");
        if valid {
            assert_eq!(
                host.snapshot("header")
                    .unwrap()
                    .manifest
                    .slots
                    .contains(&PluginSlot::MainHeader),
                manifest["slots"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("main_header"))
            );
        }
    }
}

#[test]
fn main_header_frames_accept_render_patch_visibility_and_actions() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    let node = json!({"kind":"button","key":"quota","label":"额度","action_id":"quota",
        "popover_trigger":true});
    for frame in [
        RpcFrame::request(
            "render",
            "ui.render",
            json!({"slot":"main_header","root":node}),
        ),
        RpcFrame::request(
            "patch",
            "ui.render_patch",
            json!({
                "slot":"main_header","key":"quota","node":node
            }),
        ),
        RpcFrame::event(
            "ui.slot_state",
            json!({"slot":"main_header","visible":true}),
        ),
        RpcFrame::event(
            "ui.action",
            json!({
                "slot":"main_header","source":"slot","origin":"desktop","action_id":"quota","payload":null
            }),
        ),
    ] {
        let mut wire = serde_json::to_value(frame).unwrap();
        frames.validate(&wire).unwrap();
        wire["params"]["slot"] = json!("header_tools");
        frames.validate(&wire).unwrap();
        if wire["event"] == "ui.action" {
            wire["params"]["origin"] = json!("remote");
            frames.validate(&wire).unwrap();
            wire["params"]["origin"] = json!("slot");
            assert!(!frames.is_valid(&wire));
            wire["params"].as_object_mut().unwrap().remove("origin");
            assert!(!frames.is_valid(&wire));
            wire["params"]["origin"] = json!("desktop");
        }
        wire["params"]["slot"] = json!("main_toolbar");
        assert!(!frames.is_valid(&wire));
    }
}

#[test]
fn frame_schema_validates_modal_control_and_slot_operations() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    for (params, size) in [
        (json!({"open":false}), ModalSize::Md),
        (json!({"open":true,"title":null,"size":null}), ModalSize::Md),
        (
            json!({"open":true,"title":"详情","size":"sm"}),
            ModalSize::Sm,
        ),
        (json!({"open":true,"size":"lg"}), ModalSize::Lg),
        (json!({"open":true,"size":"full"}), ModalSize::Full),
    ] {
        let request = RpcFrame::request("modal", "ui.set_modal", params.clone());
        frames
            .validate(&serde_json::to_value(request).unwrap())
            .unwrap();
        let parsed: SetModalParams = serde_json::from_value(params).unwrap();
        assert_eq!(parsed.size.unwrap_or_default(), size);
    }
    for params in [
        json!({"title":"详情"}),
        json!({"open":true,"size":"wide"}),
        json!({"open":true,"title":1}),
        json!({"open":true,"plugin_id":"other"}),
    ] {
        assert!(!frames.is_valid(&json!({"id":1,"method":"ui.set_modal","params":params})));
        assert!(serde_json::from_value::<SetModalParams>(params).is_err());
    }
    for frame in [
        RpcFrame::request(
            "render",
            "ui.render",
            json!({
                "slot":"modal","root":{"kind":"box","padding_x":"lg","padding_y":"xs",
                    "children":[{"kind":"divider","key":"separator","orientation":"vertical"}]}
            }),
        ),
        RpcFrame::request(
            "patch",
            "ui.render_patch",
            json!({
                "slot":"modal","key":"separator","node":{"kind":"divider","key":"separator"}
            }),
        ),
        RpcFrame::event("ui.slot_state", json!({"slot":"modal","visible":true})),
    ] {
        frames
            .validate(&serde_json::to_value(frame).unwrap())
            .unwrap();
    }
    assert!(!frames.is_valid(&json!({"event":"ui.render","params":{
        "slot":"modal","root":{"kind":"divider","orientation":"diagonal"}
    }})));
}

#[test]
fn command_tab_and_diff_editor_match_the_wire_schema() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    for (params, valid) in [
        (
            json!({"open":true,"title":"Diff","focus":false,"badge_tone":"accent"}),
            true,
        ),
        (json!({"open":false}), true),
        (json!({"open":true,"target_view":"current"}), true),
        (json!({"open":false,"target_view":"command"}), true),
        (json!({"open":true,"target_view":"other"}), false),
        (json!({"open":true,"target_view":null}), false),
        (json!({"open":true,"plugin_id":"other"}), false),
        (json!({"title":"Diff"}), false),
        (json!({"open":true,"badge_tone":"purple"}), false),
    ] {
        assert_eq!(
            frames.is_valid(&json!({"id":1,"method":"ui.set_command_tab","params":params})),
            valid
        );
        assert_eq!(
            serde_json::from_value::<tether_plugins::SetCommandTabParams>(params).is_ok(),
            valid
        );
    }
    let node = json!({"kind":"diff_editor","key":"diff","path":"a.rs","original":"","modified":""});
    let UiNode::DiffEditor(editor) = serde_json::from_value(node.clone()).unwrap() else {
        panic!()
    };
    assert!(editor.grow && !editor.read_only && !editor.soft_wrap);
    assert_eq!(editor.sync_mode, tether_plugins::DiffEditorSyncMode::Auto);
    for (key, value, valid) in [
        ("sync_mode", json!("auto"), true),
        ("sync_mode", json!("save_ack"), true),
        ("sync_mode", json!("reset"), true),
        ("sync_mode", json!("ack"), false),
        ("mode", json!("unified"), true),
        ("revision", json!(0), true),
        ("path", json!(" "), false),
        ("mode", json!("other"), false),
        ("revision", json!(-1), false),
        ("unknown", json!(true), false),
    ] {
        let mut root = node.clone();
        root[key] = value;
        assert_eq!(
            frames.is_valid(
                &json!({"event":"ui.render","params":{"slot":"command_tab","root":root}})
            ),
            valid,
            "{key}"
        );
        assert_eq!(serde_json::from_value::<UiNode>(root).is_ok(), valid);
    }
}

#[test]
fn frame_schema_validates_right_panel_control() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    for (params, mode) in [
        (json!({"open":false}), None),
        (
            json!({"open":true,"mode":"overlay"}),
            Some(RightPanelMode::Overlay),
        ),
        (
            json!({"open":true,"mode":"docked"}),
            Some(RightPanelMode::Docked),
        ),
    ] {
        let request = RpcFrame::request("right-panel", "ui.set_right_panel", params.clone());
        frames
            .validate(&serde_json::to_value(request).unwrap())
            .unwrap();
        let parsed: SetRightPanelParams = serde_json::from_value(params.clone()).unwrap();
        assert_eq!(parsed.mode, mode);
        assert_eq!(serde_json::to_value(parsed).unwrap(), params);
    }
    assert!(!frames.is_valid(&json!({"id":1,"method":"ui.set_right_panel"})));
    assert!(
        !frames.is_valid(&json!({"id":1,"method":"ui.set_right_panel","params":[true,"overlay"]}))
    );
    for params in [
        json!(null),
        json!({"mode":"overlay"}),
        json!({"open":"true"}),
        json!({"open":true,"mode":null}),
        json!({"open":true,"mode":"floating"}),
        json!({"open":true,"plugin_id":"other"}),
    ] {
        assert!(
            !frames.is_valid(&json!({"id":1,"method":"ui.set_right_panel","params":params})),
            "{params}"
        );
        assert!(
            serde_json::from_value::<SetRightPanelParams>(params.clone()).is_err(),
            "{params}"
        );
    }
}

#[test]
fn frame_schema_validates_popover_control_and_overlay_triggers() {
    use tether_plugins::{ui::SetPopoverParams, StatusItem};

    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    for trigger in ["right_panel_trigger", "popover_trigger"] {
        for mut node in [
            json!({"kind":"button", "label":"成员与设置", "action_id":"open"}),
            json!({"kind":"box", "children":[], "action_id":"open"}),
        ] {
            for value in [
                None,
                Some(json!(true)),
                Some(json!(false)),
                Some(json!(null)),
                Some(json!("true")),
            ] {
                if let Some(value) = &value {
                    node[trigger] = value.clone();
                }
                let valid = value.as_ref().is_none_or(Value::is_boolean);
                let frame =
                    json!({"id":1,"method":"ui.render","params":{"slot":"main_view","root":node}});
                let parsed = serde_json::from_value::<UiNode>(node.clone());
                assert_eq!(frames.is_valid(&frame), valid, "{frame}");
                assert_eq!(parsed.is_ok(), valid, "{node}");
                if let Ok(parsed) = parsed {
                    assert_eq!(
                        serde_json::to_value(parsed).unwrap().get(trigger),
                        value.as_ref().filter(|value| **value == true)
                    );
                }
            }
        }
    }
    for (params, valid) in [
        (json!({"open": true}), true),
        (json!({"open": false, "action_id": "summary"}), true),
        (json!({"action_id": "summary"}), false),
        (json!({"open": "true"}), false),
        (json!({"open": true, "action_id": null}), false),
        (json!({"open": true, "plugin_id": "other"}), false),
    ] {
        let frame = json!({"id": "popover", "method": "ui.set_popover", "params": params});
        assert_eq!(frames.is_valid(&frame), valid, "{params}");
        let decoded = serde_json::from_value::<SetPopoverParams>(params.clone());
        assert_eq!(decoded.is_ok(), valid, "{params}");
        if let Ok(decoded) = decoded {
            assert_eq!(serde_json::to_value(decoded).unwrap(), params);
        }
    }
    for (trigger, valid) in [
        (json!(true), true),
        (json!(false), true),
        (json!(null), false),
    ] {
        let item = json!({"id": "capsule", "label": "摘要", "action_id": "custom", "popover_trigger": trigger});
        let frame = json!({"event": "ui.set_status_items", "params": {"items": [item]}});
        assert_eq!(frames.is_valid(&frame), valid);
        let decoded = serde_json::from_value::<StatusItem>(item);
        assert_eq!(decoded.is_ok(), valid);
        if let Ok(decoded) = decoded {
            assert_eq!(decoded.popover_trigger, trigger == true);
            assert_eq!(
                serde_json::to_value(decoded)
                    .unwrap()
                    .get("popover_trigger"),
                (trigger == true).then_some(&trigger)
            );
        }
    }
    let states = jsonschema::draft202012::new(&json!({
        "$defs": schema["$defs"],
        "$ref": "#/$defs/AppStateResult"
    }))
    .unwrap();
    for (popover, valid) in [
        (Value::Null, true),
        (
            json!({"plugin_id": "sample", "action_id": "summary", "mode": "docked"}),
            true,
        ),
        (
            json!({"plugin_id": "sample", "action_id": "summary", "mode": "docked", "pinned": true}),
            true,
        ),
        (
            json!({"plugin_id": "sample", "action_id": "summary", "mode": "overlay", "pinned": false}),
            true,
        ),
        (
            json!({"plugin_id": "sample", "action_id": "summary", "mode": "overlay", "pinned": true}),
            false,
        ),
        (
            json!({"plugin_id": "sample", "action_id": "summary", "pinned": true}),
            false,
        ),
    ] {
        assert_eq!(
            states.is_valid(&json!({
                "theme": "light", "popover": popover,
                "motion_mode": "lively", "reduce_motion": false
            })),
            valid
        );
    }
}

#[tokio::test]
async fn popover_route_checks_manifest_and_selects_default_action() {
    use std::{fs, sync::Arc};
    use tether_core::{SqliteStore, TetherRuntime};
    use tether_plugins::{
        settings::{MemorySecretStore, PluginSettingsStore},
        BridgeFuture, HostBridge, PluginHost,
    };

    struct EchoBridge;

    impl HostBridge for EchoBridge {
        fn call_app(&self, plugin_id: &str, method: &str, params: Value) -> BridgeFuture {
            let result = json!({"plugin_id": plugin_id, "method": method, "params": params});
            Box::pin(async move { Ok(result) })
        }
    }

    let root = tempfile::tempdir().unwrap();
    for (plugin, slots, actions) in [
        ("plain", r#"["main_view"]"#, ""),
        (
            "card",
            r#"["main_view", "popover"]"#,
            r#"
[[entries.header_actions]]
id = "refresh"
mode = "action"
icon = "refresh"
label = "刷新"
[[entries.header_actions]]
id = "summary"
mode = "popover"
icon = "gauge"
label = "摘要"
"#,
        ),
    ] {
        let directory = root.path().join(plugin);
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("index.html"), "<html></html>").unwrap();
        fs::write(
            directory.join("plugin.toml"),
            format!(
                r#"
protocol_version = 3
id = "{plugin}"
name = "{plugin}"
version = "1"
entry = "python3 main.py"
slots = {slots}
[entries.rail]
target = "main_view"
icon = "list"
label = "测试"
[webview]
entry = "index.html"
{actions}
"#
            ),
        )
        .unwrap();
    }
    let host = PluginHost::discover_in_with_settings_and_bridge(
        Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap()),
        [root.path()],
        PluginSettingsStore::new(
            root.path().join("settings.json"),
            Arc::new(MemorySecretStore::default()),
        ),
        Arc::new(EchoBridge),
    );
    assert!(
        host.discovery_issues().is_empty(),
        "{:?}",
        host.discovery_issues()
    );
    for (plugin, params, code) in [
        ("plain", json!({"open": true}), "forbidden"),
        (
            "card",
            json!({"open": true, "action_id": "refresh"}),
            "invalid_params",
        ),
        (
            "card",
            json!({"open": false, "action_id": "missing"}),
            "invalid_params",
        ),
        ("card", json!([true]), "invalid_params"),
    ] {
        let error = host
            .call_webview_rpc(plugin, "ui.set_popover", params)
            .await
            .unwrap_err();
        assert_eq!(error.code, code);
    }
    for (params, expected) in [
        (
            json!({"open": true}),
            json!({"open": true, "action_id": "summary"}),
        ),
        (json!({"open": false}), json!({"open": false})),
    ] {
        assert_eq!(
            host.call_webview_rpc("card", "ui.set_popover", params)
                .await
                .unwrap(),
            json!({"plugin_id": "card", "method": "ui.set_popover", "params": expected})
        );
    }
}

#[test]
fn frame_schema_validates_turn_dispatch_and_metrics() {
    use tether_core::{SessionUsage, TurnMetrics};
    use tether_plugins::PluginTurnEvent;

    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    let dispatched = json!({"type": "turn_dispatched"});
    let event = serde_json::from_value::<PluginTurnEvent>(dispatched.clone()).unwrap();
    assert_eq!(serde_json::to_value(event).unwrap(), dispatched);
    frames
        .validate(&json!({"event": "runner.turn_event", "params": {
            "runner_id": "demo", "session_id": "s", "request_id": "r", "event": dispatched
        }}))
        .unwrap();

    let usage = SessionUsage {
        updated_at_ms: 42,
        last_turn_metrics: Some(TurnMetrics {
            ttft_ms: Some(125),
            first_text_ms: Some(200),
            duration_ms: Some(1200),
            generation_ms: Some(1025),
            tool_and_wait_ms: Some(50),
            startup_ms: Some(95),
            output_tps: Some(11.7),
            output_tokens: Some(12),
            reasoning_tokens: Some(3),
            tool_calls: Some(1),
        }),
        ..Default::default()
    };
    let mut event =
        json!({"event": "core.usage_updated", "params": {"session_id": "s", "usage": usage}});
    assert!(frames.is_valid(&event));
    let metrics = event["params"]["usage"]["last_turn_metrics"]
        .as_object_mut()
        .unwrap();
    assert_eq!(metrics["output_tokens"], 12);
    assert_eq!(metrics["reasoning_tokens"], 3);
    metrics.values_mut().for_each(|value| *value = Value::Null);
    assert!(frames.is_valid(&event));
    assert_eq!(
        serde_json::from_value::<SessionUsage>(event["params"]["usage"].clone())
            .unwrap()
            .last_turn_metrics,
        Some(TurnMetrics::default())
    );
    event["params"]["usage"]["last_turn_metrics"]["ttft_ms"] = json!(-1);
    assert!(!frames.is_valid(&event));
    event["params"]["usage"]
        .as_object_mut()
        .unwrap()
        .remove("last_turn_metrics");
    assert!(frames.is_valid(&event));
}

#[test]
fn frame_schema_validates_scroll_and_form_extensions() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    let nodes = [
        json!({"kind":"scroll", "key":"history", "grow":true, "stick_to_bottom":true, "children":[]}),
        json!({"kind":"textarea", "key":"draft", "action_id":"edit", "value":"", "rows":3,
            "max_rows":255, "submit_on_enter":true, "emit_on_change":false, "revision":u64::MAX}),
        json!({"kind":"button", "key":"submit", "action_id":"send", "label":"发送", "include_input_keys":["draft"]}),
    ];
    frames
        .validate(
            &json!({"event":"ui.render", "params":{"slot":"main_view", "root":{
                "kind":"column", "children":nodes
            }}}),
        )
        .unwrap();
    for node in &nodes {
        let decoded: UiNode = serde_json::from_value(node.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), *node);
        frames
            .validate(&json!({"id":"patch", "method":"ui.render_patch", "params":{
                "slot":"main_view", "key":node["key"], "node":node
            }}))
            .unwrap();
    }
    for (index, field, invalid) in [
        (0, "grow", json!("true")),
        (0, "stick_to_bottom", json!(1)),
        (1, "max_rows", json!(-1)),
        (1, "max_rows", json!(256)),
        (1, "submit_on_enter", json!(1)),
        (1, "emit_on_change", json!("false")),
        (1, "revision", json!(-1)),
        (1, "revision", json!(1.5)),
        (
            1,
            "revision",
            serde_json::from_str("18446744073709551616").unwrap(),
        ),
        (2, "include_input_keys", json!("draft")),
        (2, "include_input_keys", json!(["draft", 1])),
    ] {
        let mut node = nodes[index].clone();
        node[field] = invalid;
        assert!(
            !frames.is_valid(&json!({"event":"ui.render_patch", "params":{
                "slot":"main_view", "key":node["key"], "node":node
            }})),
            "{node}"
        );
        assert!(serde_json::from_value::<UiNode>(node).is_err(), "{field}");
    }
}

#[test]
fn frame_schema_validates_box_avatar_and_textarea_completions() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    let nodes = [
        json!({"kind":"box", "children":[], "surface":"primary", "fit_content":true, "accent_bar":true}),
        json!({"kind":"avatar", "name":"成员", "tone":"bot", "overlap":true,
            "size":34,"shape":"squircle","src":"avatar.png","seed":"规划者","variant":"bauhaus"}),
        json!({"kind":"textarea", "value":"", "action_id":"edit", "borderless":true, "completions":[
            {"trigger":"@", "title":"成员", "items":[
                {"value":"lead", "label":"负责人", "detail":"协调任务", "badge":"Lead", "tone":"accent",
                 "avatar_shape":"circle","avatar_src":"lead.png","avatar_seed":"lead","avatar_variant":"pixel"},
                {"value":"reviewer", "label":"审查员"}
            ]},
            {"trigger":"/", "items":[{"value":"help", "label":"帮助"}]}
        ]}),
        json!({"kind":"chat_message","role":"assistant","sender":{"name":"成员","icon":"bot",
            "avatar_shape":"squircle","avatar_src":"/tmp/member.png","avatar_seed":"🚀协作","avatar_variant":"face"}}),
    ];
    let minimal_nodes = [
        json!({"kind":"box", "children":[]}),
        json!({"kind":"avatar", "name":"成员"}),
        json!({"kind":"textarea", "value":"", "action_id":"edit"}),
    ];
    for node in nodes.iter().chain(&minimal_nodes) {
        frames
            .validate(&json!({"event":"ui.render", "params":{"slot":"main_view", "root":node}}))
            .unwrap();
        let parsed: UiNode = serde_json::from_value(node.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), *node);
    }

    for size in [
        json!("xs"),
        json!("sm"),
        json!("md"),
        json!("lg"),
        json!(18),
        json!(96),
        Value::Null,
    ] {
        let node = json!({"kind":"avatar","name":"成员","size":size,"key":null,"overlap":null,
            "tone":null,"shape":null,"src":null,"seed":null,"variant":null});
        frames
            .validate(&json!({"event":"ui.render", "params":{"slot":"main_view", "root":node}}))
            .unwrap();
        let parsed: UiNode = serde_json::from_value(node).unwrap();
        let serialized = serde_json::to_value(parsed).unwrap();
        assert_eq!(serialized["size"], size);
        if size.is_null() {
            assert_eq!(serialized, minimal_nodes[1]);
        }
    }

    for (index, field, value) in [
        (0, "/fit_content", json!("true")),
        (0, "/accent_bar", json!(1)),
        (1, "/tone", json!(true)),
        (1, "/size", json!(17)),
        (1, "/size", json!(97)),
        (1, "/size", json!(22.5)),
        (1, "/size", json!("22")),
        (1, "/size", json!("xl")),
        (1, "/size", json!(false)),
        (1, "/size", json!({"xs":null})),
        (1, "/shape", json!("square")),
        (1, "/variant", json!("random")),
        (2, "/completions/0/items/0/avatar_variant", json!("random")),
        (3, "/sender/avatar_shape", json!("square")),
        (3, "/sender/avatar_src", json!(false)),
        (2, "/borderless", json!("true")),
        (2, "/completions", json!({})),
        (2, "/completions/0", json!({"trigger":"@"})),
        (
            2,
            "/completions/0",
            json!({"trigger":"@", "items":[], "extra":true}),
        ),
        (2, "/completions/0/items/0", json!({"value":"lead"})),
        (
            2,
            "/completions/0/items/0",
            json!({"value":"lead", "label":"负责人", "extra":true}),
        ),
        (2, "/completions/0/items/0/detail", json!(false)),
    ] {
        let mut node = nodes[index].clone();
        *node.pointer_mut(field).unwrap() = value;
        let frame = json!({"event":"ui.render", "params":{"slot":"main_view", "root":node}});
        assert!(!frames.is_valid(&frame), "{node}");
        assert!(serde_json::from_value::<UiNode>(node).is_err(), "{field}");
    }
}

#[test]
fn manifest_and_frame_schemas_agree_on_wave_one_fields() {
    let manifests = jsonschema::validator_for(
        &serde_json::from_str(include_str!(
            "../../../schemas/plugin-manifest-v3.schema.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let mut manifest = json!({
        "protocol_version":3,"id":"wave-one","name":"波次一","version":"1",
        "entry":"python3 main.py","slots":["main_view","right_panel"],
        "entries":{
            "rail":{"target":"main_view","icon":"blocks","label":"波次一"},
            "header_actions":[{"id":"summary","mode":"popover","icon":"blocks","label":"摘要"}]
        }
    });
    manifest["slots"] = json!(["main_view", "right_panel", "popover"]);
    manifests.validate(&manifest).unwrap();
    let parsed: PluginManifest = serde_json::from_value(manifest.clone()).unwrap();
    assert!(!parsed.entries.rail.unwrap().context_actions);
    assert!(parsed.entries.header_actions[0].requires.is_empty());
    manifest["entries"]["rail"]["context_actions"] = json!(true);
    manifest["entries"]["header_actions"][0]["requires"] =
        json!(["session", "workspace", "runners"]);
    manifests.validate(&manifest).unwrap();
    let parsed: PluginManifest = serde_json::from_value(manifest.clone()).unwrap();
    assert!(parsed.entries.rail.unwrap().context_actions);
    assert_eq!(parsed.entries.header_actions[0].requires.len(), 3);
    let reject = |bad: Value| {
        assert!(!manifests.is_valid(&bad), "{bad}");
        assert!(serde_json::from_value::<PluginManifest>(bad).is_err());
    };
    for field in ["right_panel_scope", "popover_scope", "intents"] {
        let mut bad = manifest.clone();
        bad[field] = json!([]);
        reject(bad);
    }
    for req in [
        json!(["workspace", "workspace"]),
        json!(["unknown"]),
        Value::Null,
    ] {
        let mut bad = manifest.clone();
        bad["entries"]["header_actions"][0]["requires"] = req;
        reject(bad);
    }
    let mut bad = manifest.clone();
    bad["entries"]["header_actions"][0]["auto_open"] = json!(true);
    reject(bad);
    manifest["slots"] = json!(["right_panel", "popover"]);
    manifest["entries"]["rail"]["target"] = json!("right_panel");
    for value in [true, false] {
        manifest["entries"]["rail"]["context_actions"] = json!(value);
        reject(manifest.clone());
    }

    let schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::validator_for(&schema).unwrap();
    let tree = json!({"kind":"grid","columns":4,"grow":true,"children":[
        {"kind":"box","surface":"lane","tone":"info","height":200.0,"tooltip":"进行中",
         "drop_accept":"task","drop_action_id":"move","drop_payload":{"lane":"doing"},"children":[
            {"kind":"card","height":100.0,"tooltip":"任务","drag_type":"task","drag_payload":null,
             "drop_accept":"task","drop_action_id":"reorder","children":[
                {"kind":"text","value":"任务","max_lines":2},
                {"kind":"badge","label":"测试","action_id":"filter","payload":[1],"tooltip":"筛选"}
            ]}
        ]},
        {"kind":"textarea","key":"draft","value":"","action_id":"send","allow_images":true},
        {"kind":"button","label":"添加图片","icon":"image","icon_only":true,"tooltip":"打开选图",
         "pick_images_for_key":"draft"},
        {"kind":"image","key":"preview","data_url":"data:image/png;base64,AA==","alt":"预览",
         "width":100.0,"height":80.0,"max_width":120.0,"max_height":90.0,"radius":10.0}
    ]});
    let render =
        |root: &Value| json!({"event":"ui.render","params":{"slot":"main_view","root":root}});
    frames.validate(&render(&tree)).unwrap();
    let mut node: UiNode = serde_json::from_value(tree.clone()).unwrap();
    assert_eq!(serde_json::to_value(&node).unwrap(), tree);
    assert!(node.patch_by_key(
        "preview",
        serde_json::from_value(json!({
            "kind":"image","key":"preview","path":"/tmp/file.png","radius":"sm"
        }))
        .unwrap()
    ));

    let image = json!({"media_type":"image/png","data_base64":"AA==","filename":"图.png","width":1,"height":1});
    for method in ["core.send_prompt", "core.submit_follow_up"] {
        let frame = json!({"id":1,"method":method,"params":{"session_id":"s","prompt":"",
            "images":[image, {"path":"/tmp/file.png","mime_type":"image/png"}]}});
        frames.validate(&frame).unwrap();
    }
    let action_examples = jsonschema::validator_for(&json!({
        "$defs": schema["$defs"],
        "$ref":"#/$defs/UiActionPayload"
    }))
    .unwrap();
    for payload in [
        json!({"drag":{"id":1},"drop":null}),
        json!({"value":"","trigger":"submit","images":[image]}),
        json!({"inputs":{"draft":""},"input_images":{"draft":[image]}}),
    ] {
        action_examples.validate(&payload).unwrap();
    }
}

#[test]
fn chat_composer_round_trips_and_patches_all_action_slots() {
    let mut wire = json!({
        "kind": "chat_composer", "surface":"tinted", "key": "composer", "input_key": "draft", "value": "草稿",
        "action_id": "send", "rows": 1, "max_rows": 6, "submit_on_enter": true,
        "emit_on_change": false, "revision": 7, "allow_images": true,
        "completions": [{"trigger":"@","items":[{"value":"成员","label":"成员"}]}],
        "reply_to": {"label":"引用消息", "cancel_action_id":"cancel", "cancel_payload":{"id":1}},
        "queue": {"title":"待发送", "resume":{"label":"继续","action_id":"resume"}, "items":[{
            "id":"queued", "target":"成员", "preview":"排队消息", "image_count":2,
            "paused_hint":"已暂停", "resume":{"label":"继续","action_id":"resume","payload":{"id":"queued"}},
            "remove_action_id":"remove", "remove_payload":{"id":"queued"}
        }]},
        "active_control_index": 1, "next_control_action_id":"next", "next_control_payload":{"index":0},
        "controls": [{
            "kind":"approval","id":"approval","title":"执行确认","actor":"成员","detail":"命令",
            "options":[{"id":"allow","label":"允许","allow":true,"action_id":"respond","payload":{"id":"allow"}}],
            "extra_actions":[{"kind":"button","key":"approval-extra","label":"查看"}]
        },{
            "kind":"question","id":"question","title":"补充信息","message":"请回答两题",
            "questions":[
                {"id":"env","prompt":"环境","options":[{"value":"dev","label":"开发"}],
                 "multi_select":true,"allow_custom":true,"secret":false},
                {"id":"token","prompt":"密钥","options":[],"multi_select":false,"allow_custom":true,"secret":true}
            ],
            "submit_action_id":"answer","submit_payload":{"id":"question"},
            "skip_action_id":"skip","skip_payload":{"id":"question"},
            "extra_actions":[{"kind":"button","key":"question-extra","label":"查看"}]
        }],
        "leading_actions":[{"kind":"button","key":"attach","label":"图片","pick_images_for_key":"draft"}],
        "trailing_actions":[{"kind":"row","key":"composer-actions","children":[
            {"kind":"button","label":"发送","action_id":"send","include_input_keys":["draft"]}
        ]}],
        "footer":{"kind":"text","key":"footer","value":"状态"}
    });
    let mut node: UiNode = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(node.key(), Some("composer"));
    assert_eq!(serde_json::to_value(&node).unwrap(), wire);

    for (pointer, key) in [
        ("/controls/0/extra_actions/0", "approval-extra"),
        ("/controls/1/extra_actions/0", "question-extra"),
        ("/leading_actions/0", "attach"),
        ("/trailing_actions/0", "composer-actions"),
        ("/footer", "footer"),
    ] {
        let replacement = json!({"kind":"text","key":key,"value":"已更新"});
        assert!(node.patch_by_key(key, serde_json::from_value(replacement.clone()).unwrap()));
        *wire.pointer_mut(pointer).unwrap() = replacement;
    }
    assert_eq!(serde_json::to_value(&node).unwrap(), wire);

    let schema: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let frame =
        |root| json!({"id":"1","method":"ui.render","params":{"slot":"main_view","root":root}});
    validator.validate(&frame(wire.clone())).unwrap();

    let mut empty_question = wire.clone();
    empty_question["controls"][1]["questions"] = json!([]);
    empty_question["queue"]["items"][0]["image_count"] = json!(u32::MAX);
    let empty: UiNode = serde_json::from_value(empty_question.clone()).unwrap();
    assert_eq!(serde_json::to_value(empty).unwrap(), empty_question);
    validator.validate(&frame(empty_question)).unwrap();

    for count in [json!(-1), json!(u64::from(u32::MAX) + 1)] {
        let mut out_of_range = wire.clone();
        out_of_range["queue"]["items"][0]["image_count"] = count;
        assert!(serde_json::from_value::<UiNode>(out_of_range.clone()).is_err());
        assert!(!validator.is_valid(&frame(out_of_range)));
    }
    let mut invalid_slot = wire.clone();
    invalid_slot["footer"]["kind"] = json!("unknown");
    let mut missing_input_key = wire;
    missing_input_key
        .as_object_mut()
        .unwrap()
        .remove("input_key");
    for invalid in [invalid_slot, missing_input_key] {
        assert!(serde_json::from_value::<UiNode>(invalid.clone()).is_err());
        assert!(!validator.is_valid(&frame(invalid)));
    }
}

#[test]
fn chat_message_preserves_turn_projection_and_patches_its_slots() {
    let wire = json!({
        "kind":"chat_message","key":"msg-12","role":"assistant","appearance":"compact",
        "sender":{"name":"执行者","avatar_tone":"info","icon":"file","model":"模型",
                  "badges":[{"label":"Lead","tone":"accent"}]},
        "directions":["执行者 ↩ 你"],"reply_to":{"label":"请确认"},
        "content":"## 回答","content_format":"markdown",
        "images":[{"path":"/本地/图片.png","media_type":"image/png","alt":"截图"}],
        "source_turn":{"session_id":"session","request_id":"request"},
        "process_groups":[{"id":"group","live":true,"at_tail":true,"items":[
            {"kind":"thought","text":"核对"},
            {"kind":"tool_call","id":"read","tool_name":"读取","summary":"说明.md","ok":true}
        ]}],
        "changed_files":[],
        "collapsed":true,"collapsed_preview":"回答","timestamp":"12:30",
        "status_detail":"运行中","status_tone":"info",
        "actions":[{"kind":"button","key":"reply","label":"引用","action_id":"reply"}],
        "tags":[{"kind":"row","children":[{"kind":"badge","key":"tag","label":"协作"}]}]
    });
    let mut node: UiNode = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(node.key(), Some("msg-12"));
    assert_eq!(serde_json::to_value(&node).unwrap(), wire);
    let mut keys = Vec::new();
    node.visit(&mut |node| keys.extend(node.key().map(str::to_owned)));
    assert_eq!(keys, ["msg-12", "reply", "tag"]);
    for key in ["reply", "tag"] {
        let wire = json!({"kind":"text","key":key,"value":"已更新"});
        assert!(node.patch_by_key(key, serde_json::from_value(wire).unwrap()));
    }
    let patched = serde_json::to_value(&node).unwrap();
    assert_eq!(patched["actions"][0]["value"], "已更新");
    assert_eq!(patched["tags"][0]["children"][0]["value"], "已更新");
    let mut implicit = wire.clone();
    implicit.as_object_mut().unwrap().remove("changed_files");
    implicit.as_object_mut().unwrap().remove("process_groups");
    let implicit: UiNode = serde_json::from_value(implicit.clone()).unwrap();
    let UiNode::ChatMessage(implicit) = implicit else {
        panic!("缺少 ChatMessage");
    };
    assert!(implicit.changed_files.is_none() && implicit.process_groups.is_none());
    assert!(implicit.surface.is_none() && implicit.blocks.is_none());

    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let frame = |root| json!({"id":"1","method":"ui.render","params":{"slot":"modal","root":root}});
    validator.validate(&frame(wire.clone())).unwrap();
    validator.validate(&frame(patched)).unwrap();
    let mut ordered = json!({"kind":"chat_message","role":"assistant","surface":"elevated","card_tone":"info","card_tint":"avatar","blocks":[
        {"kind":"turn_stream","session_id":"s","request_id":"r","include":[]},
        {"kind":"custom","node":{"kind":"row","children":[{"kind":"button","label":"回复","action_id":"go","key":"inner"}]}},
        {"kind":"plan","entries":[{"content":"验证","status":"in_progress","priority":"low"}]}
    ]});
    validator.validate(&frame(ordered.clone())).unwrap();
    let mut parsed: UiNode = serde_json::from_value(ordered.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&parsed).unwrap()["card_tint"],
        "avatar"
    );
    let mut visited = false;
    parsed.visit(&mut |node| visited |= node.key() == Some("inner"));
    assert!(visited);
    assert!(parsed.patch_by_key(
        "inner",
        serde_json::from_value(json!({"kind":"text","key":"inner","value":"完成"})).unwrap()
    ));
    assert_eq!(
        serde_json::to_value(parsed).unwrap()["blocks"][1]["node"]["children"][0]["value"],
        "完成"
    );
    ordered["content"] = json!("冲突");
    assert!(!validator.is_valid(&frame(ordered.clone())));
    ordered["content"] = serde_json::Value::Null;
    ordered["blocks"][1]["node"]["children"][0] = json!({"kind":"scroll","children":[]});
    assert!(!validator.is_valid(&frame(ordered)));
    for (field, value) in [
        ("role", json!("operator")),
        ("card_tint", json!("invalid")),
        ("source_turn", json!({"session_id":"session"})),
        ("actions", json!([{"kind":"unknown"}])),
        ("padding", json!(10)),
    ] {
        let mut invalid = wire.clone();
        invalid[field] = value;
        assert!(serde_json::from_value::<UiNode>(invalid.clone()).is_err());
        assert!(!validator.is_valid(&frame(invalid)));
    }
}

#[test]
fn chat_timeline_patches_each_slot_and_validates_presentation() {
    let wire = json!({
        "kind": "chat_timeline", "key": "timeline", "anchor_key": "group:1:topic",
        "stick_to_bottom": false, "presentation": "terminal", "terminal_session_id": "session",
        "header": [{"kind":"button","key":"more","label":"加载","action_id":"earlier"}],
        "items": [{"kind":"chat_message","key":"msg-1","role":"user","content":"你好"}],
        "footer": [{"kind":"text","key":"status","value":"正在思考"}],
        "empty_state": {"kind":"text","key":"empty","value":"暂无消息"},
        "minimap":[
            {"id":"msg-0","preview":"更早","loaded":false,
             "on_jump_unloaded_action_id":"earlier","on_jump_unloaded_payload":{"before":1}},
            {"id":"msg-1","preview":"你好","loaded":true,"accent":true,"substantial":true}
        ]
    });
    let mut node: UiNode = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(node.key(), Some("timeline"));
    assert_eq!(serde_json::to_value(&node).unwrap(), wire);

    let UiNode::ChatTimeline(timeline) = &node else {
        panic!("缺少时间线");
    };
    assert_eq!(timeline.scroll_to_item, None);
    assert_eq!(timeline.scroll_to_revision, None);
    let UiNode::ChatMessage(message) = &timeline.items[0] else {
        panic!("缺少消息");
    };
    assert_eq!(message.highlighted, None);
    let identity = timeline.page_identity.clone();
    let mut keys = Vec::new();
    node.visit(&mut |node| keys.extend(node.key().map(str::to_owned)));
    assert_eq!(keys, ["timeline", "more", "msg-1", "status", "empty"]);
    for key in ["more", "msg-1", "status", "empty"] {
        let replacement = json!({"kind":"text","key":key,"value":"已更新"});
        assert!(node.patch_by_key(key, serde_json::from_value(replacement).unwrap()));
    }
    let UiNode::ChatTimeline(timeline) = &node else {
        panic!("缺少时间线");
    };
    assert!(std::sync::Arc::ptr_eq(&identity, &timeline.page_identity));
    let mut replaced = node.clone();
    assert!(replaced.patch_by_key("timeline", serde_json::from_value(wire.clone()).unwrap()));
    let UiNode::ChatTimeline(timeline) = replaced else {
        panic!("缺少替换后的时间线");
    };
    assert!(!std::sync::Arc::ptr_eq(&identity, &timeline.page_identity));
    let updated = serde_json::to_value(node).unwrap();
    assert_eq!(updated["header"][0]["value"], "已更新");
    assert_eq!(updated["items"][0]["value"], "已更新");
    assert_eq!(updated["footer"][0]["value"], "已更新");
    assert_eq!(updated["empty_state"]["value"], "已更新");
    assert_eq!(updated["minimap"], wire["minimap"]);

    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let frame =
        |root| json!({"id":"1","method":"ui.render","params":{"slot":"main_view","root":root}});
    validator.validate(&frame(wire.clone())).unwrap();
    validator.validate(&frame(updated)).unwrap();
    let mut located = wire.clone();
    located["scroll_to_item"] = json!("msg-1");
    located["scroll_to_revision"] = json!(2);
    located["items"][0]["highlighted"] = json!(true);
    let node: UiNode = serde_json::from_value(located.clone()).unwrap();
    assert_eq!(serde_json::to_value(node).unwrap(), located);
    validator.validate(&frame(located.clone())).unwrap();
    for (role, length) in [("user", 0), ("assistant", 42), ("system", u32::MAX)] {
        let mut explicit = wire.clone();
        explicit["minimap"][0]["role"] = json!(role);
        explicit["minimap"][0]["length"] = json!(length);
        let node: UiNode = serde_json::from_value(explicit.clone()).unwrap();
        assert_eq!(serde_json::to_value(node).unwrap(), explicit);
        validator.validate(&frame(explicit)).unwrap();
    }
    for (field, value) in [
        ("role", json!("bot")),
        ("length", json!(-1)),
        ("length", json!(1.5)),
        ("length", json!(4294967296_u64)),
        ("unknown", json!(true)),
    ] {
        let mut invalid = wire.clone();
        invalid["minimap"][0][field] = value;
        assert!(serde_json::from_value::<UiNode>(invalid.clone()).is_err());
        assert!(!validator.is_valid(&frame(invalid)));
    }
    located["items"][0]["highlighted"] = json!("true");
    assert!(serde_json::from_value::<UiNode>(located.clone()).is_err());
    assert!(!validator.is_valid(&frame(located)));
    for (field, invalid) in [
        ("scroll_to_item", json!(42)),
        ("scroll_to_revision", json!(-1)),
        ("presentation", json!("raw_pty")),
        ("items", json!([{"kind":"unknown"}])),
        ("minimap", json!([{"preview":"缺少键"}])),
        ("max_width", json!(720)),
    ] {
        let mut node = wire.clone();
        node[field] = invalid;
        assert!(serde_json::from_value::<UiNode>(node.clone()).is_err());
        assert!(!validator.is_valid(&frame(node)));
    }
}

#[test]
fn granted_file_result_requires_a_scoped_uuid_and_metadata() {
    let schema: serde_json::Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let result = jsonschema::draft202012::new(&schema["$defs"]["GrantFileUrlResult"]).unwrap();
    let mut grant = json!({"url":"tether-plugin://file-preview/_file/4ff32b77-0e3a-4195-8fcc-501a0d6ff833","mime_type":"application/pdf","size":842});
    result.validate(&grant).unwrap();
    grant["url"] = json!("file:///tmp/example.pdf");
    assert!(!result.is_valid(&grant));
}

#[test]
fn collaboration_manifest_and_frames_follow_v3_schema() {
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-manifest-v3.schema.json"
    ))
    .unwrap();
    let protocol: Value = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let manifests = jsonschema::draft202012::new(&manifest).unwrap();
    let frames = jsonschema::draft202012::new(&protocol).unwrap();
    let base = json!({"protocol_version":3,"id":"helper","name":"测试","version":"1","entry":"python3 main.py",
        "slots":["popover"],
        "entries":{"header_actions":[{"mode":"popover","placement":"system","label":"状态","icon":"info","id":"status"}]}
    });
    manifests.validate(&base).unwrap();
    let parsed: PluginManifest = serde_json::from_value(base.clone()).unwrap();
    assert_eq!(
        parsed.entries.header_actions[0].placement,
        tether_plugins::HeaderActionPlacement::System
    );
    let mut bad = base.clone();
    bad.as_object_mut().unwrap().remove("entry");
    assert!(!manifests.is_valid(&bad));
    for req in [json!([]), json!(["workspace"])] {
        let mut bad = base.clone();
        bad["entries"]["header_actions"][0]["requires"] = req;
        assert!(!manifests.is_valid(&bad));
        assert!(serde_json::from_value::<PluginManifest>(bad).is_err());
    }
    let context =
        json!({"view":"plugin:demo","workspace_id":"w","session_id":null,"runner_ids":["r"]});
    for (method, params) in [
        (
            "app.set_view_context",
            json!({"workspace_id":"w","runner_ids":["r"]}),
        ),
        ("app.get_focus_context", json!({})),
        (
            "ui.open_file",
            json!({"handler_id":"open","path":"/tmp/a","presentation":"inspector","context":{"view":"settings"}}),
        ),
        (
            "ui.set_right_panel",
            json!({"open":true,"role":"inspector"}),
        ),
        ("ui.set_popover", json!({"open":true})),
    ] {
        frames
            .validate(&json!({"id":1,"method":method,"params":params}))
            .unwrap();
    }
    frames
        .validate(&json!({"event":"app.focus_changed","params":context}))
        .unwrap();
    assert!(!frames.is_valid(&json!({"event":"app.focus_changed","params":{"view":"command"}})));
    for (method, params) in [
        ("app.set_view_context", json!({"view":"command"})),
        ("ui.set_right_panel", json!({"open":true,"role":"modal"})),
        ("ui.set_popover", json!({"open":true,"extra":null})),
        (
            "ui.open_file",
            json!({"handler_id":"open","path":"/tmp/a","presentation":"unknown"}),
        ),
    ] {
        assert!(
            !frames.is_valid(&json!({"id":1,"method":method,"params":params})),
            "{method}"
        );
    }
}

#[test]
fn notification_frames_validate_required_fields_and_route_shape() {
    let schema = serde_json::from_str(include_str!(
        "../../../schemas/plugin-protocol-v3.schema.json"
    ))
    .unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    let route = json!({"session_id":"s","action_id":"open","payload":[1],"subtitle":"群"});
    for (params, valid) in [
        (json!({"items":[route]}), true),
        (json!({"items":[]}), true),
        (json!({"items":[],"extra":1}), false),
        (json!({"items":[{"session_id":"s","action_id":" "}]}), false),
    ] {
        assert_eq!(
            frames
                .is_valid(&json!({"id":1,"method":"ui.set_session_notifications","params":params})),
            valid
        );
    }
    for (item, valid) in [
        (
            json!({"session_id":"s","action_id":"open","request_id":"turn","suppress_events":["question"],"suppress_when_view_active":true}),
            true,
        ),
        (
            json!({"session_id":"s","suppress_events":["completed","failed","question","approval"]}),
            true,
        ),
        (json!({"session_id":"s"}), false),
        (
            json!({"session_id":"s","suppress_events":["completed","failed","question"]}),
            false,
        ),
        (
            json!({"session_id":"s","action_id":"open","suppress_events":["failed","failed"]}),
            false,
        ),
        (
            json!({"session_id":"s","action_id":"open","suppress_events":["unknown"]}),
            false,
        ),
        (
            json!({"session_id":"s","action_id":null,"suppress_events":["completed","failed","question","approval"]}),
            false,
        ),
        (
            json!({"session_id":"s","action_id":"open","request_id":null}),
            false,
        ),
        (
            json!({"session_id":"s","action_id":"open","request_id":" "}),
            false,
        ),
        (
            json!({"session_id":"s","action_id":"open","suppress_when_view_active":null}),
            false,
        ),
    ] {
        assert_eq!(
            frames.is_valid(
                &json!({"id":1,"method":"ui.set_session_notifications","params":{"items":[item]}})
            ),
            valid,
            "{item}"
        );
    }
    for (flag, valid) in [
        (json!(true), true),
        (json!(null), false),
        (json!("true"), false),
    ] {
        assert_eq!(frames.is_valid(
            &json!({"event":"app.notify","params":{"title":"更新","action_id":"open","payload":false,"suppress_when_view_active":flag}})
        ),valid);
    }
    assert!(!frames.is_valid(&json!({"id":1,"method":"app.notify","params":{}})));
}
