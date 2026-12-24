//! 双目标（Bot + 本地执行器）MCP 工具与资源注册器。
use crate::rpc::RpcClient;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tether_core::bot_tools::{
    Arguments, BotResource, BotTool, BotToolAnnotations, BotTools, ResourceContent, ToolContent,
    ToolError, ToolReply, ToolTarget,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Arguments,
    #[serde(
        default,
        deserialize_with = "deserialize_annotations",
        skip_serializing_if = "Option::is_none"
    )]
    pub annotations: Option<BotToolAnnotations>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub targets: Option<Vec<ToolTarget>>,
}

fn deserialize_annotations<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<BotToolAnnotations>, D::Error> {
    // Serde 默认也按字段顺序接受数组，v3 只允许具名的注解对象。
    let value = Value::deserialize(deserializer)?;
    if !value.is_object() {
        return Err(serde::de::Error::custom("annotations 必须是对象"));
    }
    BotToolAnnotations::deserialize(value)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceSpec {
    pub uri: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub targets: Option<Vec<ToolTarget>>,
}

#[derive(Debug, Clone, Deserialize)]
struct ToolCallOutput {
    #[serde(default)]
    content: Vec<ToolContent>,
    #[serde(default)]
    structured_content: Option<Arguments>,
}

#[derive(Debug, Clone, Deserialize)]
struct ResourceReadOutput {
    #[serde(default)]
    contents: Vec<ResourceContent>,
}

pub(crate) struct RegisteredMcp {
    instance_id: u64,
    view: Arc<crate::host::PluginView>,
    plugin_id: String,
    default_targets: Vec<ToolTarget>,
    directory: Arc<BotTools>,
    rpc: Arc<RpcClient>,
}

impl RegisteredMcp {
    pub(crate) fn new(
        instance_id: u64,
        view: Arc<crate::host::PluginView>,
        plugin_id: String,
        default_targets: Vec<ToolTarget>,
        directory: Arc<BotTools>,
        rpc: Arc<RpcClient>,
    ) -> Self {
        Self {
            instance_id,
            view,
            plugin_id,
            default_targets: if default_targets.is_empty() {
                vec![ToolTarget::Bots, ToolTarget::Runners]
            } else {
                default_targets
            },
            directory,
            rpc,
        }
    }

    fn register(&self, apply: impl FnOnce() -> bool) -> Result<(), String> {
        // 与启停共享同一把锁，只将最终发布放在锁内。
        let data = self.view.data.lock().unwrap();
        if !data.snapshot.enabled || data.active_instance != Some(self.instance_id) || !apply() {
            return Err("插件已停用或进程实例已失效".into());
        }
        Ok(())
    }

    pub(crate) fn replace_tools(&self, specs: Vec<ToolSpec>) -> Result<(), String> {
        let mut tools = Vec::with_capacity(specs.len());
        let mut names = BTreeSet::new();
        for spec in specs {
            if spec.name.is_empty()
                || spec.name.len() > 64
                || !spec
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                || !names.insert(spec.name.clone())
            {
                return Err("MCP 工具名称无效或重复".into());
            }
            let timeout_ms = spec.timeout_ms.unwrap_or(30_000);
            if spec.description.trim().is_empty()
                || spec.description.chars().count() > 2048
                || !(1000..=600_000).contains(&timeout_ms)
                || spec.input_schema.get("type").and_then(Value::as_str) != Some("object")
            {
                return Err("MCP 工具需要有效的说明、超时和对象输入 Schema".into());
            }
            let schema = Value::Object(spec.input_schema.clone());
            let validator = Arc::new(
                jsonschema::draft202012::new(&schema)
                    .map_err(|error| format!("MCP 工具输入 Schema 无效（{error}）"))?,
            );
            let rpc = self.rpc.clone();
            let name = spec.name.clone();
            let targets = spec
                .targets
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| self.default_targets.clone());
            tools.push(BotTool {
                name: spec.name,
                description: spec.description,
                input_schema: Arc::new(spec.input_schema),
                annotations: spec.annotations,
                targets,
                call: Arc::new(move |(caller_target, caller_id), args| {
                    let rpc = rpc.clone();
                    let validator = validator.clone();
                    let name = name.clone();
                    Box::pin(async move {
                        if !validator.is_valid(&Value::Object(args.clone())) {
                            return Err(ToolError::InvalidArguments(
                                "参数不符合插件工具的输入 Schema".into(),
                            ));
                        }
                        let call_id = uuid::Uuid::new_v4().to_string();
                        let _guard = CancelOnDrop {
                            rpc: rpc.clone(),
                            call_id: call_id.clone(),
                            completed: false,
                        };
                        let value = rpc
                            .call(
                                "mcp.call_tool",
                                json!({
                                    "call_id": call_id,
                                    "caller": caller_id,
                                    "caller_target": caller_target,
                                    "tool_name": name,
                                    "arguments": args,
                                }),
                                Duration::from_millis(timeout_ms),
                            )
                            .await
                            .map_err(|error| ToolError::Execution(error.message))?;
                        let mut guard = _guard;
                        guard.completed = true;
                        let output: ToolCallOutput =
                            serde_json::from_value(value).map_err(|error| {
                                ToolError::Execution(format!("插件返回格式无效：{error}"))
                            })?;
                        Ok(ToolReply {
                            content: output.content,
                            structured: output.structured_content,
                        })
                    })
                }),
            });
        }
        self.register(|| {
            self.directory
                .replace_for_instance(&self.plugin_id, self.instance_id, tools)
        })
    }

    pub(crate) fn replace_resources(&self, specs: Vec<ResourceSpec>) -> Result<(), String> {
        let mut resources = Vec::with_capacity(specs.len());
        let mut uris = BTreeSet::new();
        for spec in specs {
            if spec.uri.trim().is_empty()
                || spec.name.trim().is_empty()
                || !uris.insert(spec.uri.clone())
            {
                return Err("MCP 资源 URI 或名称无效/重复".into());
            }
            let rpc = self.rpc.clone();
            let targets = spec
                .targets
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| self.default_targets.clone());
            resources.push(BotResource {
                uri: spec.uri,
                name: spec.name,
                description: spec.description,
                mime_type: spec.mime_type,
                targets,
                read: Arc::new(move |(caller_target, caller_id), uri| {
                    let rpc = rpc.clone();
                    Box::pin(async move {
                        let value = rpc
                            .call(
                                "mcp.read_resource",
                                json!({
                                    "caller": caller_id,
                                    "caller_target": caller_target,
                                    "uri": uri,
                                }),
                                Duration::from_secs(15),
                            )
                            .await
                            .map_err(|error| ToolError::Execution(error.message))?;
                        let output: ResourceReadOutput =
                            serde_json::from_value(value).map_err(|error| {
                                ToolError::Execution(format!("插件资源格式无效：{error}"))
                            })?;
                        Ok(output.contents)
                    })
                }),
            });
        }
        self.register(|| {
            self.directory.replace_resources_for_instance(
                &self.plugin_id,
                self.instance_id,
                resources,
            )
        })
    }
}

impl Drop for RegisteredMcp {
    fn drop(&mut self) {
        self.directory
            .clear_for_instance(&self.plugin_id, self.instance_id);
    }
}

struct CancelOnDrop {
    rpc: Arc<RpcClient>,
    call_id: String,
    completed: bool,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if !self.completed && self.rpc.is_alive() {
            self.rpc
                .try_notify("mcp.cancel_tool", json!({ "call_id": self.call_id }));
        }
    }
}
