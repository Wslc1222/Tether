//! 本机工具与资源目录。插件可向 Bot 与本地执行器双端注册工具与资源。
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};
use tokio::sync::{broadcast, watch};

pub type Arguments = Map<String, Value>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolTarget {
    #[serde(alias = "brains")]
    Bots,
    Runners,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolContent {
    Text {
        text: String,
    },
    Image {
        data: String,
        mime_type: String,
    },
    Resource {
        uri: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct ToolReply {
    pub content: Vec<ToolContent>,
    pub structured: Option<Arguments>,
}

impl ToolReply {
    pub fn text(items: Vec<String>, structured: Option<Arguments>) -> Self {
        Self {
            content: items
                .into_iter()
                .map(|text| ToolContent::Text { text })
                .collect(),
            structured,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceContent {
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
}

#[derive(Debug, Clone)]
pub enum ToolError {
    InvalidArguments(String),
    Execution(String),
}

pub type ToolFuture = Pin<Box<dyn Future<Output = Result<ToolReply, ToolError>> + Send>>;
pub type ResourceFuture =
    Pin<Box<dyn Future<Output = Result<Vec<ResourceContent>, ToolError>> + Send>>;

/// 插件声明的工具行为提示。缺省表示未声明，不作为权限依据。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BotToolAnnotations {
    #[serde(
        deserialize_with = "deserialize_hint",
        skip_serializing_if = "Option::is_none"
    )]
    pub read_only_hint: Option<bool>,
    #[serde(
        deserialize_with = "deserialize_hint",
        skip_serializing_if = "Option::is_none"
    )]
    pub destructive_hint: Option<bool>,
    #[serde(
        deserialize_with = "deserialize_hint",
        skip_serializing_if = "Option::is_none"
    )]
    pub idempotent_hint: Option<bool>,
    #[serde(
        deserialize_with = "deserialize_hint",
        skip_serializing_if = "Option::is_none"
    )]
    pub open_world_hint: Option<bool>,
}

fn deserialize_hint<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<bool>, D::Error> {
    bool::deserialize(deserializer).map(Some)
}

#[derive(Clone)]
pub struct BotTool {
    pub name: String,
    pub description: String,
    pub input_schema: Arc<Arguments>,
    pub annotations: Option<BotToolAnnotations>,
    pub targets: Vec<ToolTarget>,
    pub call: Arc<dyn Fn(String, Arguments) -> ToolFuture + Send + Sync>,
}

#[derive(Clone)]
pub struct BotResource {
    pub uri: String,
    pub name: String,
    pub description: Option<String>,
    pub mime_type: Option<String>,
    pub targets: Vec<ToolTarget>,
    pub read: Arc<dyn Fn(String, String) -> ResourceFuture + Send + Sync>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAuditEvent {
    #[serde(alias = "brain_id")]
    pub bot_id: String,
    pub tool_name: String,
    pub ok: bool,
    pub summary: String,
    pub timestamp_ms: i64,
}

pub struct BotTools {
    plugins: Mutex<BTreeMap<String, BTreeMap<String, BotTool>>>,
    resources: Mutex<BTreeMap<String, BTreeMap<String, BotResource>>>,
    changed: watch::Sender<()>,
    audit: broadcast::Sender<BotAuditEvent>,
}

impl Default for BotTools {
    fn default() -> Self {
        let (changed, _) = watch::channel(());
        let (audit, _) = broadcast::channel(128);
        Self {
            plugins: Mutex::default(),
            resources: Mutex::default(),
            changed,
            audit,
        }
    }
}

impl BotTools {
    pub fn replace(&self, plugin: &str, tools: Vec<BotTool>) {
        let mut plugins = self.plugins.lock().unwrap();
        if tools.is_empty() {
            if plugins.remove(plugin).is_none() {
                return;
            }
        } else {
            let entries = tools
                .into_iter()
                .map(|mut tool| {
                    let name = tool.name.clone();
                    tool.name = format!("{plugin}.{name}");
                    (name, tool)
                })
                .collect();
            plugins.insert(plugin.to_owned(), entries);
        }
        self.changed.send_replace(());
    }

    pub fn replace_resources(&self, plugin: &str, items: Vec<BotResource>) {
        let mut resources = self.resources.lock().unwrap();
        if items.is_empty() {
            if resources.remove(plugin).is_none() {
                return;
            }
        } else {
            let entries = items
                .into_iter()
                .map(|item| (item.uri.clone(), item))
                .collect();
            resources.insert(plugin.to_owned(), entries);
        }
        self.changed.send_replace(());
    }

    pub fn list(&self) -> Vec<BotTool> {
        self.list_for(ToolTarget::Bots)
    }

    pub fn list_for(&self, target: ToolTarget) -> Vec<BotTool> {
        self.plugins
            .lock()
            .unwrap()
            .values()
            .flat_map(|tools| tools.values())
            .filter(|tool| tool.targets.is_empty() || tool.targets.contains(&target))
            .cloned()
            .collect()
    }

    pub fn get(&self, name: &str) -> Option<BotTool> {
        self.get_for(ToolTarget::Bots, name)
    }

    pub fn get_for(&self, target: ToolTarget, name: &str) -> Option<BotTool> {
        let (plugin, local_name) = name.split_once('.')?;
        self.plugins
            .lock()
            .unwrap()
            .get(plugin)?
            .get(local_name)
            .filter(|tool| tool.targets.is_empty() || tool.targets.contains(&target))
            .cloned()
    }

    pub fn list_resources_for(&self, target: ToolTarget) -> Vec<BotResource> {
        self.resources
            .lock()
            .unwrap()
            .values()
            .flat_map(|items| items.values())
            .filter(|item| item.targets.is_empty() || item.targets.contains(&target))
            .cloned()
            .collect()
    }

    pub fn get_resource_for(&self, target: ToolTarget, uri: &str) -> Option<BotResource> {
        self.resources
            .lock()
            .unwrap()
            .values()
            .find_map(|items| items.get(uri))
            .filter(|item| item.targets.is_empty() || item.targets.contains(&target))
            .cloned()
    }

    pub fn record_audit(&self, event: BotAuditEvent) {
        let _ = self.audit.send(event);
    }

    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub fn subscribe_audit(&self) -> broadcast::Receiver<BotAuditEvent> {
        self.audit.subscribe()
    }
}
