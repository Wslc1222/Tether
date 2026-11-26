//! 路线 1 声明式 UI 插件协议与子进程宿主。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use tether_core::{
    RunnerAccountInfo, RunnerInfo, Session, SessionEvent, SessionOrigin, SessionStatus,
    SessionUsage, Workspace,
};

pub mod host;
pub mod manifest;
pub mod settings;

pub use host::{
    PluginChange, PluginHost, PluginHostError, PluginHostEvent, PluginLog, PluginSnapshot,
    PluginState,
};
pub use manifest::{
    HeaderActionMode, HeaderActionSpec, PluginDiscoveryIssue, PluginEntries, PluginManifest,
    PluginPermission, PopoverSize, SettingFieldSpec, SettingKind,
};

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSlot {
    Popover,
    RightPanel,
    SettingsSection,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginTheme {
    #[default]
    Light,
    Dark,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginAppState {
    pub theme: PluginTheme,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginSessionSummary {
    pub id: String,
    pub title: String,
    pub workspace_id: String,
    pub runner_id: String,
    pub origin: SessionOrigin,
    pub has_brain_prompt: bool,
    pub status: SessionStatus,
    pub model: Option<String>,
    pub thinking_level: Option<String>,
    pub unread: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub usage: Option<SessionUsage>,
}

impl PluginSessionSummary {
    pub fn new(session: Session, usage: Option<SessionUsage>) -> Self {
        Self {
            id: session.id,
            title: session.title,
            workspace_id: session.workspace_id,
            runner_id: session.runner_id,
            origin: session.origin,
            has_brain_prompt: session.has_brain_prompt,
            status: session.status,
            model: session.model,
            thinking_level: session.thinking_level,
            unread: session.unread,
            created_at_ms: session.created_at_ms,
            updated_at_ms: session.updated_at_ms,
            usage,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginSnapshotData {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sessions: Option<Vec<PluginSessionSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runners: Option<Vec<RunnerInfo>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<RunnerAccountInfo>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspaces: Option<Vec<Workspace>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostToPlugin {
    Init {
        protocol_version: u32,
        plugin_id: String,
        host_version: String,
        data_dir: String,
        cache_dir: String,
        app: PluginAppState,
        snapshot: PluginSnapshotData,
        settings: BTreeMap<String, Value>,
    },
    AppChanged {
        app: PluginAppState,
    },
    SessionUpdated {
        session: PluginSessionSummary,
    },
    AccountUpdated {
        account: RunnerAccountInfo,
    },
    RunnersUpdated {
        runners: Vec<RunnerInfo>,
    },
    SessionEvent {
        event: SessionEvent,
    },
    SettingsUpdated {
        settings: BTreeMap<String, Value>,
    },
    Action {
        action_id: String,
        payload: Value,
        source: String,
        slot: Option<PluginSlot>,
    },
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginToHost {
    Render {
        slot: PluginSlot,
        root: UiNode,
    },
    SetStatusItems {
        items: Vec<StatusItem>,
    },
    Refresh {
        target: RefreshTarget,
    },
    StartSession {
        workspace_id: String,
        runner_id: String,
        prompt: String,
        model: Option<String>,
        thinking_level: Option<String>,
    },
    UiEffect {
        effect: PluginUiEffect,
    },
    Log {
        level: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusItem {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RefreshTarget {
    Account { runner_id: String },
    Runners,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PluginUiEffect {
    Toast {
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
    },
    DismissPopover,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiNode {
    Row {
        children: Vec<UiNode>,
    },
    Column {
        children: Vec<UiNode>,
    },
    Grid {
        #[serde(deserialize_with = "grid_columns")]
        columns: u8,
        children: Vec<UiNode>,
    },
    Card {
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        children: Vec<UiNode>,
    },
    Section {
        title: String,
        children: Vec<UiNode>,
    },
    Tabs {
        tabs: Vec<TabItem>,
        #[serde(skip_serializing_if = "Option::is_none")]
        active_tab: Option<String>,
    },
    Divider,
    Spacer {
        #[serde(skip_serializing_if = "Option::is_none")]
        size: Option<String>,
    },
    Text {
        value: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        style: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
    },
    Badge {
        label: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
    },
    Stat {
        label: String,
        value: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        hint: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
    },
    Progress {
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        value_label: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
    },
    KeyValue {
        items: Vec<KeyValueItem>,
    },
    Markdown {
        content: String,
    },
    Code {
        content: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        language: Option<String>,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    LogList {
        entries: Vec<String>,
    },
    EmptyState {
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    Button {
        label: String,
        action_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        disabled: Option<bool>,
    },
    Input {
        value: String,
        action_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Select {
        action_id: String,
        options: Vec<SelectOption>,
        #[serde(skip_serializing_if = "Option::is_none")]
        selected: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
    },
    Switch {
        label: String,
        checked: bool,
        action_id: String,
    },
    Segmented {
        options: Vec<SelectOption>,
        #[serde(skip_serializing_if = "Option::is_none")]
        selected: Option<String>,
        action_id: String,
    },
}

fn grid_columns<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    let columns = u8::deserialize(deserializer)?;
    if !(1..=4).contains(&columns) {
        return Err(serde::de::Error::custom("grid.columns 必须在 1 到 4 之间"));
    }
    Ok(columns)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyValueItem {
    pub key: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mono: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TabItem {
    pub id: String,
    pub label: String,
    pub children: Vec<UiNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
}
