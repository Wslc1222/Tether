//! 插件能力对齐结构测试（对应 `AGENTS.md` 铁律 6）。
//!
//! 新增 `TetherRuntime` / `BotManager` 公开方法或 `UiNode` 原语时，
//! 默认须同步暴露给 v3 插件并更新 `PLUGIN_CONTRACT.md` 与 Schema；
//! 仅在符合安全/架构边界或纯内部实现时，才允许在下方豁免表显式登记理由。

use std::collections::{BTreeMap, BTreeSet};

const CORE_RUNTIME_SRC: &str = include_str!("../../tether-core/src/runtime.rs");
const CORE_RPC_SRC: &str = include_str!("../src/core_rpc.rs");
const BOT_MANAGER_SRC: &str = include_str!("../../tether-bots/src/manager.rs");
const APP_BRIDGE_SRC: &str = include_str!("../../tether-app/src/plugin_worker/bridge.rs");
const UI_SRC: &str = include_str!("../src/ui.rs");
const PLUGIN_CONTRACT_DOC: &str = include_str!("../../../PLUGIN_CONTRACT.md");
const PROTOCOL_SCHEMA_SRC: &str = include_str!("../../../schemas/plugin-protocol-v3.schema.json");
const MANIFEST_SCHEMA_SRC: &str = include_str!("../../../schemas/plugin-manifest-v3.schema.json");
const APP_RPC_SRC: &str = include_str!("../../tether-app/src/ui/plugin/rpc.rs");
const PLUGIN_HOST_SRC: &str = include_str!("../src/host.rs");
const FOCUS_SRC: &str = include_str!("../src/host/focus.rs");
const PLUGIN_PROCESS_SRC: &str = include_str!("../src/host/process.rs");
const PLUGIN_RUNNER_SRC: &str = include_str!("../src/runner.rs");

const RUNTIME_EXEMPTIONS: &[(&str, &str)] = &[
    (
        "remove_queued_prompt_deferred",
        "宿主后台调度附件回收的内部入口，插件通过 core.remove_queued 同步撤队，不暴露回收闭包",
    ),
    (
        "stage_draft_image",
        "仅宿主持有的临时文件句柄，不允许插件认领路径。图片通过 PromptImage 传入",
    ),
    (
        "send_prompt_with_options",
        "借用路径便捷入口，core.send_prompt 已通过 submit_image_sources 覆盖",
    ),
    (
        "submit_follow_up_with_options",
        "借用路径便捷入口，core.submit_follow_up 已通过 submit_image_sources 覆盖",
    ),
    (
        "list_sessions",
        "全量便捷入口，core.list_sessions 已通过 list_sessions_scoped 覆盖",
    ),
    (
        "list_session_changes",
        "全量便捷入口，core.list_session_changes 已通过 list_session_changes_scoped 覆盖",
    ),
    ("new", "宿主初始化构造器"),
    ("open_default", "宿主初始化构造器"),
    ("with_default_runners", "宿主初始化构造器"),
    (
        "subscribe",
        "宿主事件总线订阅，插件通过 events.subscribe 与 push_runtime_event 接收",
    ),
    (
        "register_runner",
        "宿主执行器注册，插件通过清单 [[runners]] 声明注册",
    ),
    (
        "register_available_runner",
        "宿主执行器注册，插件通过清单 [[runners]] 声明注册",
    ),
    (
        "unregister_runner",
        "宿主执行器生命周期清理，由插件进程退出时自动撤销",
    ),
    ("register_default_runners", "宿主启动期注册内置执行器"),
    (
        "create_session",
        "Rust 便捷重载，已由 core.create_session -> create_session_with_options 覆盖",
    ),
    (
        "create_session_with_external_id",
        "Rust 便捷重载，已由 core.create_session -> create_session_with_options 覆盖",
    ),
    (
        "send_prompt",
        "Rust 便捷重载，已由 core.send_prompt -> submit_image_sources 覆盖",
    ),
    (
        "send_prompt_with_images",
        "Rust 便捷重载，已由 core.send_prompt -> submit_image_sources 覆盖",
    ),
    (
        "submit_follow_up",
        "Rust 便捷重载，已由 core.submit_follow_up -> submit_image_sources 覆盖",
    ),
    (
        "update_session_options",
        "Rust 便捷重载，已由 core.update_session -> update_session 覆盖",
    ),
    (
        "pending_question",
        "单会话快捷读取，已由 core.list_pending_questions -> pending_questions 覆盖",
    ),
    (
        "pending_approval",
        "单会话快捷读取，已由 core.list_pending_approvals -> pending_approvals 覆盖",
    ),
    (
        "runner_brands",
        "探测前品牌快捷索引，已包含在 RunnerInfo.brand 并由 core.list_runners / host.init 暴露",
    ),
    (
        "set_runner_env",
        "宿主内部运行期环境变量注入（含本地 Runner MCP 凭据配置路径），不向插件开放篡改权限",
    ),
    (
        "set_runner_env_provider",
        "宿主内部按会话注入 Runner MCP 凭据配置路径，不允许插件替换凭据提供方",
    ),
    (
        "set_runner_session_revoker",
        "宿主内部同步撤销已删除会话的 Runner MCP 凭据，不允许插件替换或关闭撤销回调",
    ),
    (
        "remove_runner_env",
        "宿主内部运行期环境变量清理钩子，不向插件开放篡改权限",
    ),
];

const BOT_MANAGER_EXEMPTIONS: &[(&str, &str)] = &[
    ("open_default", "宿主初始化构造器"),
    ("open", "宿主初始化构造器"),
    ("default_config_path", "宿主本地配置文件路径解析"),
    (
        "descriptor",
        "单 Bot 快捷读取，已由 bots.list 返回的全量 descriptors 覆盖",
    ),
    (
        "web_url",
        "桌面网页入口解析，相关配置已由 bots.list 与 bots.get_config 覆盖",
    ),
    (
        "auto_connect",
        "桌面启动自动连接偏好，已包含在 bots.get_config 中",
    ),
    (
        "subscribe_status",
        "宿主内部状态订阅，插件通过 bots 主题接收 bots.status_changed",
    ),
    (
        "subscribe_all",
        "宿主内部状态订阅，插件通过 bots 主题接收 bots.status_changed",
    ),
    ("subscribe_adapters", "宿主内部适配器变更监听"),
    (
        "status_events",
        "宿主内部广播通道，由宿主转发为 bots.status_changed",
    ),
    ("disconnect_all_for_shutdown", "宿主进程退出清理钩子"),
];

fn extract_impl_pub_methods(source: &str, impl_header: &str) -> BTreeSet<String> {
    let mut methods = BTreeSet::new();
    let mut in_impl = false;
    for line in source.lines() {
        if !in_impl {
            if line.trim_end() == impl_header {
                in_impl = true;
            }
            continue;
        }
        if line == "}" {
            break;
        }
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed
            .strip_prefix("pub fn ")
            .or_else(|| trimmed.strip_prefix("pub async fn "))
        {
            if let Some(name) = rest
                .split(['(', '<', ' '])
                .next()
                .filter(|name| !name.is_empty())
            {
                methods.insert(name.to_owned());
            }
        }
    }
    assert!(
        !methods.is_empty(),
        "未能从源码提取 `{impl_header}` 的公开方法，请检查解析规则"
    );
    methods
}

fn production_source(source: &str) -> &str {
    source.split("\n#[cfg(test)]").next().unwrap_or(source)
}

fn is_method_called(source: &str, receiver: &str, method: &str) -> bool {
    let compact: String = production_source(source)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    compact.contains(&format!("{receiver}.{method}("))
}

fn extract_core_rpc_methods(source: &str) -> BTreeSet<String> {
    let mut methods = BTreeSet::new();
    for line in production_source(source).lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("\"core.") {
            if let Some(name) = rest.split('"').next().filter(|name| !name.is_empty()) {
                methods.insert(name.to_owned());
            }
        }
    }
    assert!(
        !methods.is_empty(),
        "未能从 core_rpc.rs 提取 core.* 方法，请检查解析规则"
    );
    methods
}

fn extract_ui_enum_variants(source: &str, name: &str) -> BTreeSet<String> {
    let declaration = format!("pub enum {name} {{");
    let mut kinds = BTreeSet::new();
    let mut in_enum = false;
    for line in source.lines() {
        if !in_enum {
            if line.trim_end() == declaration {
                in_enum = true;
            }
            continue;
        }
        if line == "}" {
            break;
        }
        if let Some(rest) = line.strip_prefix("    ") {
            let first = rest.chars().next();
            if first.is_some_and(|ch| ch.is_ascii_uppercase()) {
                if let Some(variant) = rest
                    .split([' ', '{', '(', ','])
                    .next()
                    .filter(|name| !name.is_empty())
                {
                    kinds.insert(to_snake_case(variant));
                }
            }
        }
    }
    assert!(
        !kinds.is_empty(),
        "未能从 ui.rs 提取 {name} 枚举，请检查解析规则"
    );
    kinds
}

fn to_snake_case(pascal: &str) -> String {
    let mut out = String::with_capacity(pascal.len() + 4);
    for (index, ch) in pascal.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if index > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn assert_exemption_map(exemptions: &[(&str, &str)], label: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for &(name, reason) in exemptions {
        assert!(
            !reason.trim().is_empty(),
            "{label} 豁免项 `{name}` 必须填写非空理由（见 AGENTS.md 铁律 6）"
        );
        assert!(
            map.insert(name.to_owned(), reason.to_owned()).is_none(),
            "{label} 豁免表存在重复项 `{name}`"
        );
    }
    map
}

#[test]
fn tether_runtime_public_methods_are_exposed_or_explicitly_exempt() {
    let methods = extract_impl_pub_methods(CORE_RUNTIME_SRC, "impl TetherRuntime {");
    let exemptions = assert_exemption_map(RUNTIME_EXEMPTIONS, "RUNTIME_EXEMPTIONS");

    let missing: Vec<_> = methods
        .iter()
        .filter(|name| {
            !is_method_called(CORE_RPC_SRC, "runtime", name) && !exemptions.contains_key(*name)
        })
        .cloned()
        .collect();
    assert!(
        missing.is_empty(),
        "发现未暴露给插件且未登记豁免的 TetherRuntime 公开方法：{missing:?}。\n\
         按 AGENTS.md 铁律 6，请在 crates/tether-plugins/src/core_rpc.rs 同步暴露对应 core.* RPC\
         （并更新 PLUGIN_CONTRACT.md 与 schemas/plugin-protocol-v3.schema.json），\
         或仅在符合安全/架构边界时将其与理由加入本测试的 RUNTIME_EXEMPTIONS。"
    );

    let stale: Vec<_> = exemptions
        .keys()
        .filter(|name| !methods.contains(*name) || is_method_called(CORE_RPC_SRC, "runtime", name))
        .cloned()
        .collect();
    assert!(
        stale.is_empty(),
        "RUNTIME_EXEMPTIONS 中存在已失效或已被 core_rpc.rs 暴露的冗余条目：{stale:?}，请清理。"
    );
}

#[test]
fn core_rpc_methods_are_documented_in_plugin_contract() {
    let methods = extract_core_rpc_methods(CORE_RPC_SRC);
    let undocumented: Vec<_> = methods
        .iter()
        .filter(|name| !PLUGIN_CONTRACT_DOC.contains(&format!("`core.{name}`")))
        .cloned()
        .collect();
    assert!(
        undocumented.is_empty(),
        "以下 core.* RPC 已在 core_rpc.rs 实现，但未写入 PLUGIN_CONTRACT.md：{undocumented:?}。\n\
         按 AGENTS.md 铁律 6，请同步更新 PLUGIN_CONTRACT.md（以及需要参数校验时的 schemas/plugin-protocol-v3.schema.json）。"
    );
}

#[test]
fn bot_manager_public_methods_are_exposed_or_explicitly_exempt() {
    let methods = extract_impl_pub_methods(BOT_MANAGER_SRC, "impl BotManager {");
    let exemptions = assert_exemption_map(BOT_MANAGER_EXEMPTIONS, "BOT_MANAGER_EXEMPTIONS");

    let missing: Vec<_> = methods
        .iter()
        .filter(|name| {
            !is_method_called(APP_BRIDGE_SRC, "manager", name) && !exemptions.contains_key(*name)
        })
        .cloned()
        .collect();
    assert!(
        missing.is_empty(),
        "发现未通过 HostBridge 暴露给插件且未登记豁免的 BotManager 公开方法：{missing:?}。\n\
         按 AGENTS.md 铁律 6，请在 crates/tether-app/src/plugin_worker/bridge.rs 同步暴露对应 bots.* 能力\
         （并更新 PLUGIN_CONTRACT.md 与 Schema），或仅在纯内部能力时将其与理由加入 BOT_MANAGER_EXEMPTIONS。"
    );

    let stale: Vec<_> = exemptions
        .keys()
        .filter(|name| {
            !methods.contains(*name) || is_method_called(APP_BRIDGE_SRC, "manager", name)
        })
        .cloned()
        .collect();
    assert!(
        stale.is_empty(),
        "BOT_MANAGER_EXEMPTIONS 中存在已失效或已被 bridge.rs 暴露的冗余条目：{stale:?}，请清理。"
    );
}

#[test]
fn ui_node_variants_are_synced_in_schema_and_contract() {
    let kinds = extract_ui_enum_variants(UI_SRC, "UiNode");
    let slots = extract_ui_enum_variants(UI_SRC, "PluginSlot");
    let architecture = include_str!("../../../ARCHITECTURE.md");
    assert!(architecture.contains(&format!(
        "{} 个槽位复用 {} 个 GPUI 原语",
        slots.len(),
        kinds.len()
    )));
    let inventory = PLUGIN_CONTRACT_DOC
        .lines()
        .find(|line| line.contains("个原语使用蛇形"))
        .expect("缺少声明式 UI 原语总表");
    assert!(inventory.contains(&format!("{} 个原语", kinds.len())));
    let missing_in_schema: Vec<_> = kinds
        .iter()
        .filter(|kind| !PROTOCOL_SCHEMA_SRC.contains(&format!("\"const\": \"{kind}\"")))
        .cloned()
        .collect();
    assert!(
        missing_in_schema.is_empty(),
        "以下 UiNode 原语未同步到 schemas/plugin-protocol-v3.schema.json：{missing_in_schema:?}。\n\
         按 AGENTS.md 铁律 6，新增声明式 UI 原语必须同步更新协议 Schema。"
    );

    let missing_in_doc: Vec<_> = kinds
        .iter()
        .filter(|kind| !inventory.contains(&format!("`{kind}`")))
        .cloned()
        .collect();
    assert!(
        missing_in_doc.is_empty(),
        "以下 UiNode 原语未同步到 PLUGIN_CONTRACT.md：{missing_in_doc:?}。\n\
         按 AGENTS.md 铁律 6，新增声明式 UI 原语必须同步更新 PLUGIN_CONTRACT.md。"
    );
}

#[test]
fn context_actions_is_a_leaf_in_the_header_schema() {
    use serde_json::{json, Value};

    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let mut frame = json!({"event":"ui.render","params":{"slot":"main_header","root":{"kind":"context_actions"}}});
    assert!(validator.is_valid(&frame));
    frame["params"]["root"]["key"] = json!("tools");
    assert!(validator.is_valid(&frame));
    frame["params"]["root"]["children"] = json!([]);
    assert!(!validator.is_valid(&frame));
}

#[test]
fn avatar_fields_match_on_sender_and_completion_items() {
    let schema: serde_json::Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let defs = &schema["$defs"];
    let mobile = include_str!("../../../mobile/PROTOCOL.md");
    for field in [
        "avatar_shape",
        "avatar_src",
        "avatar_seed",
        "avatar_variant",
    ] {
        let sender = &defs["ChatMessageSender"]["properties"][field];
        assert!(!sender.is_null(), "{field}");
        assert_eq!(sender, &defs["CompletionItem"]["properties"][field]);
        assert!(
            PLUGIN_CONTRACT_DOC.contains(field) && mobile.contains(field),
            "{field}"
        );
    }
}

#[test]
fn selectable_text_matches_the_v3_wire_schema() {
    use serde_json::{json, Value};

    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    for selectable in [None, Some(false), Some(true)] {
        let mut node = json!({"kind": "text", "value": "可选文本"});
        if let Some(selectable) = selectable {
            node["selectable"] = json!(selectable);
        }
        let parsed: tether_plugins::UiNode = serde_json::from_value(node.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), node);
        let frame = json!({
            "id": "render", "method": "ui.render",
            "params": {"slot": "main_view", "root": node}
        });
        assert!(validator.is_valid(&frame));
    }
}

#[test]
fn motion_preferences_and_node_fields_match_the_v3_wire_schema() {
    use serde_json::{json, Value};

    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let state = jsonschema::draft202012::new(&json!({
        "$defs": schema["$defs"],
        "$ref": "#/$defs/AppStateResult"
    }))
    .unwrap();
    for (mode, reduced) in [("crisp", true), ("lively", false)] {
        let event = json!({"event":"app.motion_changed","params":{
            "motion_mode":mode,"reduce_motion":reduced
        }});
        assert!(validator.is_valid(&event), "{event}");
        let request = json!({"id":1,"method":"app.set_motion_mode","params":{"mode":mode}});
        assert!(validator.is_valid(&request), "{request}");
        assert!(state.is_valid(&json!({
            "theme":"light",
            "motion_mode":mode,
            "reduce_motion":reduced,
            "right_panel":{"mode":"docked","open":false,"plugin_id":null},
            "popover":null,
            "modal":null
        })));
    }
    assert!(PLUGIN_HOST_SRC.contains("app.motion_changed"));
    assert!(APP_RPC_SRC.contains("app.set_motion_mode"));
    assert!(PLUGIN_CONTRACT_DOC.contains("`app.motion_changed`"));
    for node in [
        json!({"kind":"box","children":[],"enter":"slide_up","visible":false}),
        json!({"kind":"card","children":[],"enter":"fade","visible":true}),
        json!({"kind":"alert","message":"更新中","enter":"none","visible":true}),
        json!({"kind":"section","title":"状态","children":[],"enter":"fade","visible":false}),
        json!({"kind":"text","value":"生成中","shimmer":true}),
        json!({"kind":"badge","label":"运行中","dot":true,"pulse":true}),
        json!({"kind":"dot","pulse":true}),
        json!({"kind":"progress","variant":"circle","value":0.5}),
        json!({"kind":"skeleton","lines":3,"secondary":true}),
    ] {
        let frame =
            json!({"id":"render","method":"ui.render","params":{"slot":"main_view","root":node}});
        assert!(validator.is_valid(&frame), "{frame}");
    }
    for field in ["motion_mode", "reduce_motion"] {
        assert!(APP_RPC_SRC.contains(field));
        assert!(PLUGIN_CONTRACT_DOC.contains(&format!("`{field}`")));
    }
    assert!(PLUGIN_CONTRACT_DOC.contains("`motionchange`"));
}

#[test]
fn mcp_tool_annotations_round_trip_and_match_the_v3_wire_schema() {
    use serde_json::{json, Value};
    use tether_plugins::mcp::ToolSpec;

    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let wire = jsonschema::draft202012::new(&schema).unwrap();
    let legacy = json!({
        "name":"lookup", "description":"查询", "input_schema":{"type":"object"},
        "targets":["bots"], "timeout_ms":1000
    });
    let register =
        |tool: &Value| json!({"id":1,"method":"mcp.register_tools","params":{"tools":[tool]}});
    let full = json!({
        "read_only_hint":false, "destructive_hint":true,
        "idempotent_hint":true, "open_world_hint":false
    });
    for field in full.as_object().unwrap().keys() {
        assert!(PLUGIN_CONTRACT_DOC.contains(&format!("`{field}`")));
    }
    for hints in [
        None,
        Some(json!({})),
        Some(json!({"open_world_hint":false})),
        Some(full),
    ] {
        let mut tool = legacy.clone();
        if let Some(hints) = hints {
            tool["annotations"] = hints;
        }
        wire.validate(&register(&tool)).unwrap();
        let parsed: ToolSpec = serde_json::from_value(tool.clone()).unwrap();
        assert_eq!(json!(parsed), tool);
    }
    for invalid in [
        json!(null),
        json!([]),
        json!({"read_only_hint":"true"}),
        json!({"destructive_hint":1}),
        json!({"idempotent_hint":null}),
        json!({"open_world_hint":{}}),
        json!({"readOnlyHint":true}),
    ] {
        let mut tool = legacy.clone();
        tool["annotations"] = invalid;
        assert!(!wire.is_valid(&register(&tool)), "{tool}");
        assert!(
            serde_json::from_value::<ToolSpec>(tool.clone()).is_err(),
            "{tool}"
        );
    }
}

#[test]
fn title_generation_frames_and_results_match_the_v3_wire_schema() {
    use serde_json::{json, Value};
    use tether_core::{GeneratedTitle, TitleGenerationConfig};

    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let frames = jsonschema::draft202012::new(&schema).unwrap();
    let config = TitleGenerationConfig::default();
    for frame in [
        json!({"id":1,"method":"core.get_title_generation_config","params":{}}),
        json!({"id":2,"method":"core.set_title_generation_config","params":{"enabled":true}}),
        json!({"event":"core.title_generation_config_updated","params":config}),
        json!({"id":3,"method":"core.generate_session_title","params":{"session_id":"s","apply":true}}),
        json!({"id":4,"method":"core.generate_session_title","params":{
            "messages":[{"role":"assistant","text":"已完成"}],"prompt":"概括","max_chars":12,
            "runner_id":"r","model":"m","thinking_level":"low","service_tier":"default"
        }}),
    ] {
        frames.validate(&frame).unwrap();
    }
    for frame in [
        json!({"id":1,"method":"core.set_title_generation_config","params":{"model":"m"}}),
        json!({"event":"core.title_generation_config_updated","params":{"config":config}}),
        json!({"event":"core.title_generation_config_updated","params":{"enabled":true}}),
        json!({"id":2,"method":"core.generate_session_title","params":{"messages":[{"text":"缺少角色"}]}}),
        json!({"id":3,"method":"core.generate_session_title","params":{"text":"正文","max_chars":0}}),
        json!({"id":4,"method":"core.generate_session_title","params":{"apply":true}}),
    ] {
        assert!(!frames.is_valid(&frame), "{frame}");
    }
    let result = jsonschema::draft202012::new(&json!({
        "$defs":schema["$defs"], "$ref":"#/$defs/GeneratedTitle"
    }))
    .unwrap();
    let title = GeneratedTitle {
        title: "新标题".into(),
        applied: false,
        runner_id: "r".into(),
        model: None,
    };
    result.validate(&json!(title)).unwrap();
    assert!(!result.is_valid(&json!({"title":"仅有标题"})));
}

#[test]
fn workspace_and_native_interaction_contracts_are_synced() {
    for (source, methods) in [
        (
            CORE_RPC_SRC,
            &[
                "core.list_workspace_groups",
                "core.create_workspace_group",
                "core.rename_workspace_group",
                "core.delete_workspace_group",
                "core.move_workspace",
                "core.reorder_workspaces",
                "core.reorder_workspace_groups",
                "core.list_runner_commands",
                "core.get_title_generation_config",
                "core.set_title_generation_config",
                "core.generate_session_title",
            ][..],
        ),
        (
            APP_RPC_SRC,
            &[
                "app.locate_active_session",
                "app.quick_look",
                "webview.grant_file_url",
                "webview.grant_html_preview",
                "webview.revoke_file_url",
                "ui.set_modal",
                "ui.set_popover",
            ][..],
        ),
        (
            PLUGIN_PROCESS_SRC,
            &[
                "ui.set_modal",
                "ui.set_popover",
                "webview.grant_file_url",
                "webview.grant_html_preview",
                "webview.revoke_file_url",
                "app.quick_look",
            ][..],
        ),
        (
            PLUGIN_HOST_SRC,
            &[
                "ui.open_file",
                "core.workspace_changed",
                "core.permission_mode_updated",
                "core.title_generation_config_updated",
            ][..],
        ),
        (
            FOCUS_SRC,
            &[
                "app.set_view_context",
                "app.get_focus_context",
                "app.focus_changed",
                "app.set_view_scope",
                "app.get_view_scope",
                "app.view_scope_changed",
            ][..],
        ),
        (PLUGIN_RUNNER_SRC, &["runner.list_commands"][..]),
    ] {
        for method in methods {
            assert!(
                source.contains(&format!("\"{method}\"")),
                "{method} 缺少实现"
            );
            assert!(PLUGIN_CONTRACT_DOC.contains(method), "{method} 缺少契约");
            assert!(
                PROTOCOL_SCHEMA_SRC.contains(&format!("\"const\": \"{method}\"")),
                "{method} 缺少协议 Schema"
            );
        }
    }
    for field in ["popover_trigger", "last_turn_metrics", "turn_dispatched"] {
        assert!(PLUGIN_CONTRACT_DOC.contains(field), "{field} 缺少契约");
        assert!(
            PROTOCOL_SCHEMA_SRC.contains(&format!("\"{field}\"")),
            "{field} 缺少协议 Schema"
        );
    }
    for field in [
        "file_handlers",
        "placement",
        "context_actions",
        "requires",
        "supports_commands",
        "commands",
    ] {
        assert!(MANIFEST_SCHEMA_SRC.contains(&format!("\"{field}\"")));
        assert!(PLUGIN_CONTRACT_DOC.contains(field));
    }
}

#[test]
fn plugin_slots_are_synced_in_both_schemas_and_contract() {
    let slots = extract_ui_enum_variants(UI_SRC, "PluginSlot");
    for (name, source) in [
        ("plugin-manifest-v3", MANIFEST_SCHEMA_SRC),
        ("plugin-protocol-v3", PROTOCOL_SCHEMA_SRC),
    ] {
        let schema: serde_json::Value = serde_json::from_str(source).unwrap();
        let declared: BTreeSet<_> = schema["$defs"]["Slot"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|slot| slot.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(slots, declared, "{name} 的 Slot 枚举必须与 PluginSlot 一致");
    }
    for slot in slots {
        assert!(
            PLUGIN_CONTRACT_DOC.contains(&format!("`{slot}`")),
            "PLUGIN_CONTRACT.md 缺少 {slot} 槽位说明"
        );
    }
}

#[test]
fn remote_surface_methods_and_events_match_schema_and_contract() {
    for field in ["popover_size", "popover_header", "panel_header"] {
        assert!(MANIFEST_SCHEMA_SRC.contains(field));
        assert!(PROTOCOL_SCHEMA_SRC.contains(field));
        assert!(PLUGIN_CONTRACT_DOC.contains(field));
        assert!(include_str!("../../../mobile/PROTOCOL.md").contains(field));
    }
    let remote = include_str!("../src/host/remote.rs");
    let surfaces = include_str!("../src/host/remote/surface.rs");
    let names: BTreeSet<_> = [remote, surfaces, PLUGIN_PROCESS_SRC]
        .into_iter()
        .flat_map(|source| source.split('"'))
        .filter(|name| {
            name.starts_with("plugins.")
                && name.len() > "plugins.".len()
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || matches!(c, '.' | '_'))
        })
        .collect();
    for name in names {
        assert!(
            PROTOCOL_SCHEMA_SRC.contains(&format!("\"{name}\"")),
            "Schema 缺少 {name}"
        );
        assert!(PLUGIN_CONTRACT_DOC.contains(name), "契约缺少 {name}");
    }
}

#[test]
fn desktop_controls_round_trip_and_match_both_v3_schemas() {
    use serde_json::{json, Value};
    use tether_plugins::{
        manifest::SettingsSectionPosition, ui::StatusItem, PluginManifest, UiNode,
    };

    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let wire = jsonschema::draft202012::new(&schema).unwrap();
    let manifest: Value = serde_json::from_str(MANIFEST_SCHEMA_SRC).unwrap();
    let manifests = jsonschema::draft202012::new(&manifest).unwrap();
    let mut plugin = json!({"protocol_version":3,"id":"example","name":"示例","version":"1","entry":"python3 main.py","slots":["settings_section"]});
    for (value, expected) in [
        (None, SettingsSectionPosition::Bottom),
        (Some("top"), SettingsSectionPosition::Top),
    ] {
        if let Some(value) = value {
            plugin["settings_section_position"] = json!(value);
        }
        manifests.validate(&plugin).unwrap();
        assert_eq!(
            serde_json::from_value::<PluginManifest>(plugin.clone())
                .unwrap()
                .settings_section_position,
            expected
        );
    }
    for tone in ["accent", "success", "warning", "danger", "info", "muted"] {
        let params = json!({"target":"rail","dot":true,"tone":tone,"tooltip":"已连接"});
        wire.validate(&json!({"event":"ui.set_badge","params":params}))
            .unwrap();
        serde_json::from_value::<tether_plugins::BadgeState>(params).unwrap();
    }
    for params in [
        json!({"target":"rail","tone":"bot"}),
        json!({"target":"rail","tooltip":"  "}),
    ] {
        assert!(!wire.is_valid(&json!({"method":"ui.set_badge","id":1,"params":params})));
    }
    let node = json!({"kind":"box","reveal_on_hover":true,"children":[
        {"kind":"row","reveal_on_hover":true,"children":[
            {"kind":"button","label":"更多","menu_items":[{"label":"删除","icon":"trash","tone":"danger","disabled":true,"action_id":"delete","payload":{"file":"a"}}]},
            {"kind":"button","label":"保存","diff_key":"a","diff_action":"save"},
            {"kind":"button","label":"放弃","diff_key":"a","diff_action":"discard"},
            {"kind":"button","label":"下一处","diff_key":"a","diff_action":"next_hunk"},
            {"kind":"button","label":"上一处","diff_key":"a","diff_action":"prev_hunk"}
        ]},
        {"kind":"chat_message","role":"assistant","card_tone":"accent","actions_visibility":"hover","timestamp":"12:25","content":"完成"}
    ]});
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<UiNode>(node.clone()).unwrap()).unwrap(),
        node
    );
    let mut frame = json!({"event":"ui.render","params":{"slot":"settings_section","root":node}});
    wire.validate(&frame).unwrap();
    // 即使按钮有普通 action_id，也不能用它绕过 Diff 字段的成对约束。
    for extra in [
        json!({"diff_action":"save"}),
        json!({"diff_key":"a"}),
        json!({"diff_key":null,"diff_action":null}),
        json!({"diff_kee":"a"}),
    ] {
        let mut invalid = json!({"kind":"button","label":"保存","action_id":"fallback"});
        invalid
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let event = json!({"event":"ui.render","params":{"slot":"main_view","root":invalid}});
        assert!(!wire.is_valid(&event), "{event}");
        assert!(
            serde_json::from_value::<UiNode>(invalid.clone()).is_err(),
            "{invalid}"
        );
    }
    frame["params"]["root"]["children"][0]["children"][1]["diff_action"] = json!("delete");
    assert!(!wire.is_valid(&frame));
    assert!(serde_json::from_value::<UiNode>(frame["params"]["root"].clone()).is_err());
    for active in [false, true] {
        let mut item = json!({"id":"quota","label":"额度"});
        if active {
            item["active"] = json!(true);
        }
        assert_eq!(
            serde_json::from_value::<StatusItem>(item.clone())
                .unwrap()
                .active,
            active
        );
        wire.validate(&json!({"event":"ui.set_status_items","params":{"items":[item]}}))
            .unwrap();
    }
    let mut nav = json!({"id":1,"method":"app.navigate","params":{"view":"settings","section":"plugins","plugin_id":"example"}});
    wire.validate(&nav).unwrap();
    nav["params"]["section"] = json!("unknown");
    assert!(!wire.is_valid(&nav));
}

#[test]
fn attachment_cleanup_frames_require_confirmation_token() {
    use serde_json::{json, Value};
    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let runtime =
        tether_core::TetherRuntime::new(tether_core::SqliteStore::open_in_memory().unwrap())
            .unwrap();
    let scan = runtime.scan_orphan_attachments().unwrap();
    let cleanup = runtime.cleanup_orphan_attachments(&scan.token).unwrap();
    for (name, result) in [
        ("AttachmentScan", json!(scan)),
        ("AttachmentCleanup", json!(cleanup)),
    ] {
        jsonschema::draft202012::new(&schema["$defs"][name])
            .unwrap()
            .validate(&result)
            .unwrap();
    }
    assert!(!validator.is_valid(&json!({"id":1,"method":"core.scan_orphan_attachments"})));
    for (method, params, valid) in [
        ("core.scan_orphan_attachments", json!({}), true),
        ("core.scan_orphan_attachments", Value::Null, false),
        (
            "core.scan_orphan_attachments",
            json!({"path":"/tmp"}),
            false,
        ),
        ("core.cleanup_orphan_attachments", json!({}), false),
        (
            "core.cleanup_orphan_attachments",
            json!({"token":"scan"}),
            true,
        ),
        (
            "core.cleanup_orphan_attachments",
            json!({"token":"scan","path":"/tmp/a"}),
            false,
        ),
    ] {
        assert_eq!(
            validator.is_valid(&json!({"id":1,"method":method,"params":params})),
            valid
        );
    }
}

#[test]
fn mcp_events_contract_schema_and_webview_denylist_are_synced() {
    use serde_json::{json, Value};
    use tether_plugins::mcp::EventSpec;

    for method in ["mcp.register_events", "mcp.emit_event"] {
        assert!(
            PLUGIN_PROCESS_SRC.contains(&format!("\"{method}\"")),
            "{method} 缺少 host/process.rs 分发实现"
        );
        assert!(
            PLUGIN_HOST_SRC.contains(&format!("\"{method}\"")),
            "{method} 缺少 host.rs WebView 禁用声明"
        );
        assert!(
            PLUGIN_CONTRACT_DOC.contains(&format!("`{method}`")),
            "{method} 缺少 PLUGIN_CONTRACT.md 契约说明"
        );
        assert!(
            PROTOCOL_SCHEMA_SRC.contains(&format!("\"const\": \"{method}\"")),
            "{method} 缺少 plugin-protocol-v3.schema.json 定义"
        );
    }
    let manifest_schema: Value = serde_json::from_str(MANIFEST_SCHEMA_SRC).unwrap();
    let mcp_desc = manifest_schema["properties"]["mcp"]["description"]
        .as_str()
        .unwrap();
    assert!(
        mcp_desc.contains("事件"),
        "plugin-manifest-v3.schema.json 中 [mcp] 描述应包含事件默认目标"
    );
    for keyword in [
        "events/list",
        "events/subscribe",
        "events/unsubscribe",
        "webhook-signature",
        "262144",
    ] {
        assert!(
            PLUGIN_CONTRACT_DOC.contains(keyword),
            "PLUGIN_CONTRACT.md 缺少 MCP Events 契约关键词：{keyword}"
        );
    }

    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let wire = jsonschema::draft202012::new(&schema).unwrap();

    // EventSpec 合法与非法帧及 serde deny_unknown_fields 校验。
    let base_event = json!({
        "name": "task_done",
        "description": "任务完成通知",
        "input_schema": {"type": "object", "properties": {"group_id": {"type": "string"}}},
        "payload_schema": {"type": "object", "required": ["task_id"]},
    });
    for targets in [None, Some(json!(null)), Some(json!(["bots"]))] {
        let mut event = base_event.clone();
        if let Some(targets) = targets {
            event["targets"] = targets;
        }
        let frame =
            json!({"id": 1, "method": "mcp.register_events", "params": {"events": [event]}});
        wire.validate(&frame).unwrap();
        let parsed: EventSpec = serde_json::from_value(event).unwrap();
        assert_eq!(parsed.name, "task_done");
    }
    let mut bad_event_name = base_event.clone();
    bad_event_name["name"] = json!("bad.name");
    let mut bad_event_desc = base_event.clone();
    bad_event_desc["description"] = json!("   ");
    let mut bad_event_schema = base_event.clone();
    bad_event_schema["payload_schema"] = json!({"type": "array"});
    let mut bad_event_extra = base_event.clone();
    bad_event_extra["extra"] = json!(true);
    for invalid in [
        json!({"id": 1, "method": "mcp.register_events", "params": {"events": [bad_event_name]}}),
        json!({"id": 1, "method": "mcp.register_events", "params": {"events": [bad_event_desc]}}),
        json!({"id": 1, "method": "mcp.register_events", "params": {"events": [bad_event_schema]}}),
        json!({"id": 1, "method": "mcp.register_events", "params": {"events": [bad_event_extra]}}),
        json!({"id": 1, "method": "mcp.register_events", "params": {"events": [], "extra": 1}}),
    ] {
        assert!(!wire.is_valid(&invalid), "{invalid}");
    }
    assert!(serde_json::from_value::<EventSpec>(bad_event_extra).is_err());

    // mcp.emit_event 合法与非法帧校验。
    for frame in [
        json!({"id": 2, "method": "mcp.emit_event", "params": {"name": "task_done", "data": {"task_id": "1"}}}),
        json!({"id": 2, "method": "mcp.emit_event", "params": {"name": "task_done", "event_id": "evt_a.b:1-2", "timestamp_ms": 1700000000000_i64, "data": {}}}),
        json!({"id": 2, "method": "mcp.emit_event", "params": {"name": "task_done", "event_id": null, "timestamp_ms": null, "data": {}}}),
    ] {
        wire.validate(&frame).unwrap();
    }
    let long_id = "a".repeat(129);
    for invalid in [
        json!({"id": 2, "method": "mcp.emit_event", "params": {"name": "task_done"}}),
        json!({"id": 2, "method": "mcp.emit_event", "params": {"name": "task_done", "data": []}}),
        json!({"id": 2, "method": "mcp.emit_event", "params": {"name": "task_done", "event_id": "bad id", "data": {}}}),
        json!({"id": 2, "method": "mcp.emit_event", "params": {"name": "task_done", "event_id": long_id, "data": {}}}),
        json!({"id": 2, "method": "mcp.emit_event", "params": {"name": "task_done", "timestamp_ms": "now", "data": {}}}),
        json!({"id": 2, "method": "mcp.emit_event", "params": {"name": "task_done", "timestamp_ms": 9223372036854775808_u64, "data": {}}}),
        json!({"id": 2, "method": "mcp.emit_event", "params": {"name": "task_done", "data": {}, "extra": true}}),
    ] {
        assert!(!wire.is_valid(&invalid), "{invalid}");
    }

    // 响应结果 $defs 校验。
    let register_result = jsonschema::draft202012::new(&json!({
        "$defs": schema["$defs"],
        "$ref": "#/$defs/McpRegisterEventsResult"
    }))
    .unwrap();
    register_result.validate(&json!({"count": 1})).unwrap();
    assert!(!register_result.is_valid(&json!({"count": -1})));
    assert!(!register_result.is_valid(&json!({"count": 1, "extra": true})));

    let emit_result = jsonschema::draft202012::new(&json!({
        "$defs": schema["$defs"],
        "$ref": "#/$defs/McpEmitEventResult"
    }))
    .unwrap();
    emit_result
        .validate(&json!({"event_id": "evt_123"}))
        .unwrap();
    assert!(!emit_result.is_valid(&json!({"event_id": "bad id"})));
    assert!(!emit_result.is_valid(&json!({"event_id": "evt_123", "extra": true})));
}

#[test]
fn appearance_rpc_and_opt_in_event_match_desktop_and_schema() {
    use serde_json::{json, Value};
    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    for (method, params, valid) in [
        ("app.get_appearance", json!({}), true),
        ("app.get_appearance", json!({"extra":0}), false),
        ("app.set_reading_width", json!({"mode":"standard"}), true),
        ("app.set_reading_width", json!({"mode":"wide"}), true),
        ("app.set_reading_width", json!({"mode":"full"}), false),
        (
            "app.set_reading_width",
            json!({"mode":"wide","extra":1}),
            false,
        ),
        ("app.set_theme", json!({"mode":"system"}), true),
        ("app.set_theme", json!({"mode":"auto"}), false),
        ("app.set_accent", json!({"hex":"#00AAff"}), true),
        ("app.set_accent", json!({"hex":null}), true),
        ("app.set_accent", json!({"hex":"#aab"}), false),
        ("app.set_accent", json!({}), false),
    ] {
        assert!(APP_RPC_SRC.contains(method) && PLUGIN_CONTRACT_DOC.contains(method));
        let frame = json!({"id":1,"method":method,"params":params});
        assert_eq!(validator.is_valid(&frame), valid, "{frame}");
    }
    assert!(PLUGIN_HOST_SRC.contains("app.appearance_changed"));
    let mut frame = json!({"event":"app.appearance_changed","params":{
        "reading_width":"wide","theme_preference":"system","theme":"dark","accent_hex":"#0D9488",
        "motion_mode":"crisp","reduce_motion":true,"tokens":{"--tether-accent":"#ffffff"}
    }});
    assert!(validator.is_valid(&frame));
    frame["params"]["reduce_motion"] = json!(false);
    assert!(!validator.is_valid(&frame));
}

#[test]
fn progressive_surface_requests_and_notifications_are_strict_v3_frames() {
    use serde_json::{json, Value};
    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let manifest: Value = serde_json::from_str(MANIFEST_SCHEMA_SRC).unwrap();
    let remote = &schema["$defs"]["PluginRemoteSummary"]["properties"]["entries"]["properties"]
        ["header_actions"]["items"]["properties"];
    for field in ["auto_dock", "fullscreen_mode"] {
        let local = &manifest["$defs"]["HeaderAction"]["properties"][field];
        assert!(PLUGIN_CONTRACT_DOC.contains(field));
        assert!(remote[field].is_object() && local.is_object());
        for key in ["default", "type", "enum"] {
            assert_eq!(remote[field][key], local[key], "{field}.{key}");
        }
    }
    for mode in ["card", "panel", "tab", "overlay", "docked"] {
        let valid = matches!(mode, "card" | "panel" | "tab");
        let request = json!({"id":1,"method":"ui.set_surface","params":{"open":true,"mode":mode,"entry_id":"files"}});
        assert_eq!(validator.is_valid(&request), valid);
        let event = json!({"event":"ui.surface_changed","params":{"entry_id":"files","mode":mode,"visible":true}});
        assert_eq!(validator.is_valid(&event), valid);
    }
    for params in [
        json!({}),
        json!({"open":true,"mode":null}),
        json!({"open":true,"other":2}),
    ] {
        assert!(!validator.is_valid(&json!({"id":1,"method":"ui.set_surface","params":params})));
    }
    for name in [
        "ui.set_surface",
        "ui.surface_changed",
        "header_tools",
        "right_surface",
    ] {
        assert!(
            PLUGIN_CONTRACT_DOC.contains(name) && PROTOCOL_SCHEMA_SRC.contains(name),
            "{name}"
        );
    }
}

#[test]
fn node_styles_and_graphics_match_v3_and_patch_as_leaves() {
    use serde_json::{json, Value};
    use tether_plugins::UiNode;
    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    let frame =
        |node: &Value| json!({"event":"ui.render","params":{"slot":"main_view","root":node}});
    let legacy = json!({"kind":"text","style":"caption","value":"状态"});
    let parsed: UiNode = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), legacy);
    let style = json!({
        "padding":[2,4],"margin":[1,2,-3,4],"radius":[4,0,4,0],"position":"absolute","left":-1,
        "gradient":{"from":"$surface.island","to":{"light":"#FFFFFF","dark":"#161616AA"},"angle_deg":90},
        "hover":{"bg":"$tint.selected","translate_y":-2},"active":{"opacity":0.5},
        "transition":{"duration":"fast","easing":"spring"}
    });
    let vector = json!({"kind":"vector","key":"icon","width":32,"height":32,"view_box":[0,0,16,16],"commands":[
        {"kind":"rect","x":0,"y":0,"width":16,"height":16,"fill":"$canvas"},
        {"kind":"round_rect","x":0,"y":0,"width":16,"height":16,"radius":4,"fill":"$surface.inset"},
        {"kind":"circle","cx":8,"cy":8,"r":4,"fill":"$accent"},
        {"kind":"arc","cx":8,"cy":8,"r":6,"start_deg":-90,"end_deg":180,"stroke":"$accent.fg"},
        {"kind":"line","x1":0,"y1":1,"x2":5,"y2":3,"stroke":"$status.warning"},
        {"kind":"polyline","points":[[1,2],[3,4]],"stroke_width":2,"opacity":0.25},
        {"kind":"polygon","points":[[1,2],[3,4],[5,2]],"fill":"$accent"}
    ]});
    let ring = json!({"kind":"chart","variant":"ring","key":"usage","value":0.5,"color":"$accent","ring_width":4,"subtitle":"用量"});
    for mut node in [
        legacy,
        json!({"kind":"box","children":[]}),
        json!({"kind":"row","children":[]}),
        json!({"kind":"column","children":[]}),
        json!({"kind":"card","children":[]}),
        json!({"kind":"grid","columns":2,"children":[]}),
        json!({"kind":"section","title":"标题","children":[]}),
        json!({"kind":"badge","label":"标记"}),
        json!({"kind":"button","label":"发送","action_id":"submit"}),
        json!({"kind":"stat","label":"今日","value":"5"}),
        json!({"kind":"progress","value":0.5}),
        vector.clone(),
        ring.clone(),
        json!({"kind":"chart","variant":"bar","groups":[{"label":"本周","series":[{"value":10,"color":"$accent"}]}],"stacked":true}),
        json!({"kind":"chart","variant":"sparkline","points":vec![0;256],"color":"$status.ok","area":true}),
        json!({"kind":"chart","variant":"meter","items":[{"title":"今日","value":0.75,"color":"$status.ok","reset":"明天"}]}),
    ] {
        node["node_style"] = style.clone();
        assert!(validator.is_valid(&frame(&node)), "{node}");
        let parsed: UiNode =
            serde_json::from_value(node.clone()).unwrap_or_else(|e| panic!("{node} {e}"));
        assert!(parsed.node_style().is_some());
        let serialized = serde_json::to_value(&parsed).unwrap();
        assert!(validator.is_valid(&frame(&serialized)), "{serialized}");
        if node["kind"] == "text" {
            assert_eq!(serialized["style"], "caption");
        }
        assert_eq!(
            serde_json::from_value::<UiNode>(serialized).unwrap(),
            parsed
        );
    }
    let mut tree: UiNode =
        serde_json::from_value(json!({"kind":"column","children":[ring,vector]})).unwrap();
    let mut keys = Vec::new();
    tree.visit(&mut |n| keys.extend(n.key().map(str::to_owned)));
    assert_eq!(keys, ["usage", "icon"]);
    for key in keys {
        assert!(tree.patch_by_key(
            &key,
            serde_json::from_value(json!({"kind":"text","value":"完成"})).unwrap()
        ));
    }
    let strip = json!({"kind":"tab_strip","items":[],"select_action_id":"select","reorder_action_id":"move"});
    assert!(validator.is_valid(&frame(&strip)));
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<UiNode>(strip.clone()).unwrap()).unwrap(),
        strip
    );
}

#[test]
fn node_style_and_graphics_reject_invalid_wire_values() {
    use serde_json::{json, Value};
    use tether_plugins::{ui::Fraction, UiNode};
    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    for n in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(Fraction::try_from(n).is_err());
    }
    let text = |style: Value| json!({"kind":"text","value":"状态","node_style":style});
    let vector =
        |commands: Value| json!({"kind":"vector","width":16,"height":16,"commands":commands});
    for node in [
        text(json!({"bg":"#ffffff"})),
        text(json!({"bg":"$unknown"})),
        text(json!({"bg":{"light":"#112233","dark":"#1122XX"}})),
        text(json!({"padding":[0,1,2]})),
        text(json!({"width":1e80})),
        text(json!({"margin":-4097})),
        text(json!({"radius":[1,2]})),
        text(json!({"opacity":1.1})),
        text(json!({"active":{"scale":1}})),
        text(json!({"z_index":1})),
        json!({"kind":"text","value":"状态","style":{"bg":"$canvas"}}),
        json!({"kind":"chart","variant":"ring","value":1.1,"color":"$accent"}),
        json!({"kind":"chart","variant":"ring","value":1,"color":"$accent","points":[]}),
        json!({"kind":"chart","variant":"bar","groups":[]}),
        json!({"kind":"chart","variant":"sparkline","color":"$accent","points":vec![1;257]}),
        json!({"kind":"chart","variant":"meter","items":[{"title":"x","color":"$accent","value":-1}]}),
        vector(json!([{"kind":"svg","value":"<svg/>"}])),
        vector(json!([{"kind":"polygon","points":[[0,1],[2,3]]}])),
        vector(json!([{"kind":"circle","cx":4097,"cy":0,"r":1}])),
        vector(json!([{"kind":"circle","cx":0,"cy":0,"r":1,"svg":""}])),
        vector(json!(vec![
            json!({"kind":"circle","cx":0,"cy":0,"r":1});
            257
        ])),
        json!({"kind":"vector","width":32,"height":32,"view_box":[0,0,0,10],"commands":[]}),
        json!({"kind":"tab_strip","items":[],"select_action_id":"select","reorder_action_id":"  "}),
    ] {
        assert!(
            serde_json::from_value::<UiNode>(node.clone()).is_err(),
            "Rust 接受了 {node}"
        );
        assert!(
            !validator.is_valid(
                &json!({"id":42,"method":"ui.render","params":{"slot":"main_view","root":node}})
            ),
            "Schema 接受了 {node}"
        );
    }
}

#[test]
fn graphics_limits_count_nested_series_and_paths_together() {
    use serde_json::json;
    use tether_plugins::UiNode;

    for count in [128, 129] {
        let group =
            json!({"label":"样本","series":vec![json!({"value":1,"color":"$accent"});count]});
        let path = json!({"kind":"polyline","points":vec![[1,2];count]});
        for node in [
            json!({"kind":"chart","variant":"bar","groups":[group,group]}),
            json!({"kind":"vector","width":20,"height":20,"commands":[path,path]}),
        ] {
            let parsed = serde_json::from_value::<UiNode>(node);
            if count == 128 {
                assert!(parsed.is_ok());
            } else {
                assert!(parsed.unwrap_err().to_string().contains("256"));
            }
        }
    }
}

#[test]
fn message_surfaces_and_blocks_match_schema_and_contract() {
    let src = include_str!("../src/ui/chat.rs");
    let schema: serde_json::Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let section = PLUGIN_CONTRACT_DOC
        .split("### ChatMessageSurface 与 ChatMessageBlock")
        .nth(1)
        .unwrap()
        .split("### ")
        .next()
        .unwrap();
    for (name, field) in [
        ("ChatMessageSurface", "enum"),
        ("ChatMessageBlock", "oneOf"),
    ] {
        let variants = extract_ui_enum_variants(src, name);
        let wire: BTreeSet<_> = schema["$defs"][name][field]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                v.as_str()
                    .or_else(|| v["properties"]["kind"]["const"].as_str())
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(variants, wire);
        for v in variants {
            let prefix = if field == "enum" { "-" } else { "|" };
            assert!(
                section
                    .lines()
                    .any(|line| line.starts_with(&format!("{prefix} `{v}` "))),
                "{v}"
            );
        }
    }
}

#[test]
fn structured_process_items_and_runner_snapshots_share_content_schema() {
    use serde_json::{json, Value};
    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let validator = |name: &str| {
        jsonschema::draft202012::new(
            &json!({"$defs":schema["$defs"],"$ref":format!("#/$defs/{name}")}),
        )
        .unwrap()
    };
    let runner = validator("PluginRunnerEvent");
    let process = validator("ChatProcessItem");
    let mut tool = json!({"type":"tool_call","kind":"execute","call_id":"c","tool_name":"sh","summary":"检查","status":"completed","ok":true,
        "locations":[{"path":"a","line":1}],"content":[{"type":"text","text":"结果"},{"type":"terminal","command":"test","output":"ok","exit_code":0},{"type":"diff","path":"x","patch":"+x","truncated":true,"original_bytes":9000}]});
    for value in [
        &tool,
        &json!({"type":"plan","entries":[{"content":"编译","status":"in_progress","priority":"low"}]}),
        &json!({"type":"plan","entries":[]}),
    ] {
        runner.validate(value).unwrap();
        serde_json::from_value::<tether_plugins::PluginTurnEvent>(value.clone()).unwrap();
        serde_json::from_value::<tether_core::SessionEventKind>(value.clone()).unwrap();
    }
    tool.as_object_mut().unwrap().remove("type");
    tool["tool_kind"] = json!("execute");
    tool["kind"] = json!("tool_call");
    process.validate(&tool).unwrap();
    let parsed: tether_plugins::ui::ChatProcessItem = serde_json::from_value(tool.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), tool);
    tool["content"][1]["env"] = json!({"secret":"blocked"});
    assert!(!process.is_valid(&tool));
    assert!(serde_json::from_value::<tether_plugins::ui::ChatProcessItem>(tool).is_err());
    let src = include_str!("../../tether-core/src/event.rs");
    for name in ["ToolCallKind", "ToolCallStatus", "ToolCallContent"] {
        let variants = extract_ui_enum_variants(src, name);
        let def = &schema["$defs"][name];
        let wire: BTreeSet<_> = def["enum"]
            .as_array()
            .or_else(|| def["oneOf"].as_array())
            .unwrap()
            .iter()
            .map(|v| {
                v.as_str()
                    .or_else(|| v["properties"]["type"]["const"].as_str())
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(variants, wire);
        for key in variants {
            assert!(PLUGIN_CONTRACT_DOC.contains(&key));
        }
    }
}

#[test]
fn update_rpc_and_events_use_a_closed_redacted_schema() {
    use serde_json::{json, Value};
    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    for (method, params, valid) in [
        ("app.get_update_state", json!({}), true),
        ("app.check_for_updates", json!({}), true),
        (
            "app.check_for_updates",
            json!({"custom_url":"https://invalid"}),
            false,
        ),
        ("app.set_auto_check_updates", json!({"enabled":false}), true),
        (
            "app.set_auto_check_updates",
            json!({"enabled":"yes"}),
            false,
        ),
        (
            "app.set_auto_check_updates",
            json!({"enabled":true,"url":"x"}),
            false,
        ),
    ] {
        assert!(APP_RPC_SRC.contains(method) && PLUGIN_CONTRACT_DOC.contains(method));
        let frame = json!({"id":1,"method":method,"params":params});
        assert_eq!(validator.is_valid(&frame), valid, "{frame}");
    }
    assert!(MANIFEST_SCHEMA_SRC.contains("updates"));
    assert!(PLUGIN_HOST_SRC.contains("app.update_changed"));
    let event = json!({"event":"app.update_changed","params":{
        "source_kind":"custom","auto_check":true,"phase":"available",
        "version_name":"1.0","version_code":1,"available_version_code":2,
        "file_size":100,"received":0,"can_install":false,"error_code":null,"summary":"有新版本可用"
    }});
    assert!(validator.is_valid(&event));
    for field in [
        "custom_url",
        "effective_url",
        "download_url",
        "path",
        "error_code",
        "source_kind",
    ] {
        let mut invalid = event.clone();
        invalid["params"][field] = json!("https://private.invalid");
        assert!(!validator.is_valid(&invalid), "{field}");
    }
}

#[test]
fn runner_activity_and_session_activity_are_transient_and_payload_free() {
    use serde_json::{json, Value};
    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA_SRC).unwrap();
    let validator = jsonschema::draft202012::new(&schema).unwrap();
    for (event, valid) in [
        (json!({"kind":"activity"}), true),
        (json!({"type":"activity"}), true),
        (json!({"kind":"activity","rawOutput":"unexpected"}), false),
        (json!({"type":"activity","text":"unexpected"}), false),
    ] {
        let frame = json!({"event":"runner.turn_event","params":{
            "runner_id":"test","session_id":"s","request_id":"r","event":event
        }});
        assert_eq!(validator.is_valid(&frame), valid, "{frame}");
    }
    for (params, valid) in [
        (json!({"session_id":"s","request_id":"r"}), true),
        (json!({"session_id":"s"}), false),
        (
            json!({"session_id":"s","request_id":"r","content":"raw"}),
            false,
        ),
    ] {
        assert_eq!(
            validator.is_valid(&json!({"event":"core.session_activity","params":params})),
            valid
        );
    }
    assert!(
        serde_json::from_value::<tether_core::SessionEventKind>(json!({"type":"activity"}))
            .is_err()
    );
    assert!(PLUGIN_HOST_SRC.contains("core.session_activity"));
    assert!(PLUGIN_RUNNER_SRC.contains("RunnerEvent::Activity"));
    assert!(
        PLUGIN_CONTRACT_DOC.contains("core.session_activity")
            && MANIFEST_SCHEMA_SRC.contains("core.session_activity")
    );
}
