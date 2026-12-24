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
pub struct BotTool<C = String> {
    pub name: String,
    pub description: String,
    pub input_schema: Arc<Arguments>,
    pub annotations: Option<BotToolAnnotations>,
    pub targets: Vec<ToolTarget>,
    pub call: Arc<dyn Fn(C, Arguments) -> ToolFuture + Send + Sync>,
}

#[derive(Clone)]
pub struct BotResource<C = String> {
    pub uri: String,
    pub name: String,
    pub description: Option<String>,
    pub mime_type: Option<String>,
    pub targets: Vec<ToolTarget>,
    pub read: Arc<dyn Fn(C, String) -> ResourceFuture + Send + Sync>,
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

#[derive(Debug, Clone)]
pub struct BotEvent {
    pub name: String,
    pub description: String,
    pub input_schema: Arc<Arguments>,
    pub payload_schema: Arc<Arguments>,
    pub targets: Vec<ToolTarget>,
}
#[derive(Debug, Clone)]
pub struct PublishedBotEvent {
    pub event_id: String,
    pub name: String,
    pub timestamp_ms: i64,
    pub data: Arguments,
    pub targets: Vec<ToolTarget>,
}
type Caller = (ToolTarget, String);

impl<C: 'static> BotTool<C> {
    fn map_caller<D>(&self, map: impl Fn(D) -> C + Send + Sync + 'static) -> BotTool<D> {
        let call = self.call.clone();
        BotTool {
            name: self.name.clone(),
            description: self.description.clone(),
            targets: self.targets.clone(),
            input_schema: self.input_schema.clone(),
            annotations: self.annotations,
            call: Arc::new(move |id, args| call(map(id), args)),
        }
    }
}

impl<C: 'static> BotResource<C> {
    fn map_caller<D>(&self, map: impl Fn(D) -> C + Send + Sync + 'static) -> BotResource<D> {
        let read = self.read.clone();
        BotResource {
            uri: self.uri.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            targets: self.targets.clone(),
            mime_type: self.mime_type.clone(),
            read: Arc::new(move |id, uri| read(map(id), uri)),
        }
    }
}

#[derive(Default)]
struct Directory {
    events: BTreeMap<String, BotEvent>,
    instance_id: u64,
    retired: bool,
    tools: BTreeMap<String, BotTool<Caller>>,
    resources: BTreeMap<String, BotResource<Caller>>,
}

pub struct BotTools {
    events_tx: broadcast::Sender<PublishedBotEvent>,
    plugins: Mutex<BTreeMap<String, Directory>>,
    changed: watch::Sender<()>,
    audit: broadcast::Sender<BotAuditEvent>,
}

impl Default for BotTools {
    fn default() -> Self {
        let (changed, _) = watch::channel(());
        let (audit, _) = broadcast::channel(128);
        Self {
            plugins: Mutex::default(),
            events_tx: broadcast::channel(256).0,
            changed,
            audit,
        }
    }
}

impl BotTools {
    fn update(&self, plugin: &str, instance_id: u64, apply: impl FnOnce(&mut Directory)) -> bool {
        let mut plugins = self.plugins.lock().unwrap();
        let dir = plugins.entry(plugin.to_owned()).or_default();
        if instance_id < dir.instance_id || (instance_id == dir.instance_id && dir.retired) {
            return false;
        }
        if instance_id > dir.instance_id {
            *dir = Directory {
                instance_id,
                ..Default::default()
            };
        }
        apply(dir);
        self.changed.send_replace(());
        true
    }

    pub fn replace(&self, plugin: &str, tools: Vec<BotTool>) {
        self.replace_for_instance(
            plugin,
            0,
            tools
                .into_iter()
                .map(|entry| entry.map_caller(|(_, id)| id))
                .collect(),
        );
    }

    pub fn replace_resources(&self, plugin: &str, items: Vec<BotResource>) {
        self.replace_resources_for_instance(
            plugin,
            0,
            items
                .into_iter()
                .map(|entry| entry.map_caller(|(_, id)| id))
                .collect(),
        );
    }

    pub fn replace_for_instance(
        &self,
        plugin: &str,
        instance_id: u64,
        tools: Vec<BotTool<Caller>>,
    ) -> bool {
        self.update(plugin, instance_id, |dir| {
            dir.tools = tools
                .into_iter()
                .map(|mut tool| {
                    let name = tool.name.clone();
                    tool.name = format!("{plugin}.{name}");
                    (name, tool)
                })
                .collect();
        })
    }

    pub fn replace_resources_for_instance(
        &self,
        plugin: &str,
        instance_id: u64,
        items: Vec<BotResource<Caller>>,
    ) -> bool {
        self.update(plugin, instance_id, |dir| {
            dir.resources = items
                .into_iter()
                .map(|item| (item.uri.clone(), item))
                .collect();
        })
    }

    pub fn replace_events_for_instance(
        &self,
        plugin: &str,
        instance_id: u64,
        events: Vec<BotEvent>,
    ) -> bool {
        self.update(plugin, instance_id, |dir| {
            dir.events = events
                .into_iter()
                .map(|mut event| {
                    event.name = format!("{plugin}.{}", event.name);
                    (event.name.clone(), event)
                })
                .collect();
        })
    }
    pub fn list_events_for(&self, target: ToolTarget) -> Vec<BotEvent> {
        let mut events: Vec<_> = self
            .plugins
            .lock()
            .unwrap()
            .values()
            .flat_map(|dir| dir.events.values())
            .filter(|e| e.targets.is_empty() || e.targets.contains(&target))
            .cloned()
            .collect();
        events.sort_by(|a, b| a.name.cmp(&b.name));
        events
    }
    pub fn get_event_for(&self, target: ToolTarget, name: &str) -> Option<BotEvent> {
        let (plugin, _) = name.rsplit_once('.')?;
        self.plugins
            .lock()
            .unwrap()
            .get(plugin)?
            .events
            .get(name)
            .filter(|e| e.targets.is_empty() || e.targets.contains(&target))
            .cloned()
    }
    pub fn publish_event(&self, event: PublishedBotEvent) {
        let _ = self.events_tx.send(event);
    }
    pub fn subscribe_events(&self) -> broadcast::Receiver<PublishedBotEvent> {
        self.events_tx.subscribe()
    }
    pub fn clear_for_instance(&self, plugin: &str, instance_id: u64) {
        self.clear(plugin, Some(instance_id));
    }

    pub fn clear_plugin(&self, plugin: &str) {
        self.clear(plugin, None);
    }

    fn clear(&self, plugin: &str, instance: Option<u64>) {
        let mut plugins = self.plugins.lock().unwrap();
        let Some(dir) = plugins.get_mut(plugin) else {
            return;
        };
        if instance.is_some_and(|id| id != dir.instance_id) {
            return;
        }
        dir.retired = dir.instance_id != 0;
        if !dir.events.is_empty() || !dir.tools.is_empty() || !dir.resources.is_empty() {
            dir.events.clear();
            dir.tools.clear();
            dir.resources.clear();
            self.changed.send_replace(());
        }
    }

    pub fn list(&self) -> Vec<BotTool> {
        self.list_for(ToolTarget::Bots)
    }

    pub fn list_for(&self, target: ToolTarget) -> Vec<BotTool> {
        self.plugins
            .lock()
            .unwrap()
            .values()
            .flat_map(|dir| dir.tools.values())
            .filter(|tool| tool.targets.is_empty() || tool.targets.contains(&target))
            .map(|entry| entry.map_caller(move |id| (target, id)))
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
            .tools
            .get(local_name)
            .filter(|tool| tool.targets.is_empty() || tool.targets.contains(&target))
            .map(|entry| entry.map_caller(move |id| (target, id)))
    }

    pub fn list_resources_for(&self, target: ToolTarget) -> Vec<BotResource> {
        self.plugins
            .lock()
            .unwrap()
            .values()
            .flat_map(|dir| dir.resources.values())
            .filter(|item| item.targets.is_empty() || item.targets.contains(&target))
            .map(|entry| entry.map_caller(move |id| (target, id)))
            .collect()
    }

    pub fn get_resource_for(&self, target: ToolTarget, uri: &str) -> Option<BotResource> {
        self.plugins
            .lock()
            .unwrap()
            .values()
            .filter_map(|dir| dir.resources.get(uri))
            .find(|item| item.targets.is_empty() || item.targets.contains(&target))
            .map(|entry| entry.map_caller(move |id| (target, id)))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_follow_instance_and_target() {
        let tools = BotTools::default();
        let changed = tools.subscribe();
        let event = BotEvent {
            name: "done".into(),
            description: "完成".into(),
            input_schema: Arc::default(),
            payload_schema: Arc::default(),
            targets: vec![ToolTarget::Bots],
        };
        assert!(tools.replace_events_for_instance("a.b", 2, vec![event]));
        tools.clear_for_instance("a.b", 1);
        assert!(!tools.replace_events_for_instance("a.b", 1, vec![]));
        assert!(tools.get_event_for(ToolTarget::Bots, "a.b.done").is_some());
        assert!(tools.list_events_for(ToolTarget::Runners).is_empty());
        let mut rx = changed.clone();
        rx.borrow_and_update();
        tools.clear_plugin("a.b");
        assert!(rx.has_changed().unwrap());
        assert!(tools.list_events_for(ToolTarget::Bots).is_empty());
        assert!(!tools.replace_events_for_instance("a.b", 2, vec![]));
    }
    #[test]
    fn a_new_instance_replaces_the_entire_directory_and_rejects_late_writes() {
        let directory = BotTools::default();
        let tool = || BotTool {
            name: "echo".into(),
            description: "echo".into(),
            input_schema: Default::default(),
            annotations: None,
            targets: vec![],
            call: Arc::new(|_, _| Box::pin(async { Ok(ToolReply::default()) })),
        };
        let resource = || BotResource {
            uri: "test://status".into(),
            name: "status".into(),
            description: None,
            mime_type: None,
            targets: vec![],
            read: Arc::new(|_, _| Box::pin(async { Ok(vec![]) })),
        };
        assert!(directory.replace_for_instance("test", 1, vec![tool()]));
        assert!(directory.replace_resources_for_instance("test", 2, vec![resource()]));
        assert!(directory.get("test.echo").is_none());
        assert!(!directory.replace_for_instance("test", 1, vec![tool()]));
        directory.clear_for_instance("test", 1);
        assert!(directory
            .get_resource_for(ToolTarget::Bots, "test://status")
            .is_some());
        directory.clear_plugin("test");
        assert!(!directory.replace_resources_for_instance("test", 2, vec![resource()]));
        assert!(directory.list_resources_for(ToolTarget::Bots).is_empty());
        assert!(directory.replace_for_instance("test", 3, vec![tool()]));
        assert!(directory.get("test.echo").is_some());
    }
}
