//! 路线 1 声明式 UI 插件协议与子进程宿主。
//!
//! 每个插件为独立子进程（Python / Node / Go / Shell / Rust 均可），
//! 通过 `stdin/stdout` NDJSON 与主程序通信，由 GPUI 统一渲染受限声明式原语。

use serde::{Deserialize, Serialize};
use tether_core::SessionEvent;

pub mod host;
pub mod manifest;

pub use host::{
    PluginChange, PluginHost, PluginHostError, PluginHostEvent, PluginLog, PluginSnapshot,
    PluginState,
};
pub use manifest::{PluginDiscoveryIssue, PluginManifest};

/// 主程序提供的 4 个固定挂载槽位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSlot {
    LeftRail,
    RightPanel,
    StatusBar,
    SettingsSection,
}

/// 宿主 -> 插件（NDJSON 单行消息）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostToPlugin {
    Init {
        plugin_id: String,
    },
    SessionEvent {
        event: SessionEvent,
    },
    Action {
        action_id: String,
        #[serde(default)]
        payload: serde_json::Value,
    },
    Shutdown,
}

/// 插件 -> 宿主（NDJSON 单行消息）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginToHost {
    Render {
        slot: PluginSlot,
        root: UiNode,
    },
    StartSession {
        workspace_id: String,
        runner_id: String,
        prompt: String,
    },
    Log {
        level: String,
        message: String,
    },
}

/// 路线 1 受限声明式 UI 原语（保持主程序 GPUI 渲染器极简可控）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UiNode {
    Row {
        children: Vec<UiNode>,
    },
    Column {
        children: Vec<UiNode>,
    },
    Card {
        title: Option<String>,
        children: Vec<UiNode>,
    },
    Tabs {
        tabs: Vec<TabItem>,
        active_tab: Option<String>,
    },
    Text {
        value: String,
        #[serde(default)]
        muted: bool,
    },
    Badge {
        label: String,
        #[serde(default)]
        tone: Option<String>,
    },
    Markdown {
        content: String,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    LogList {
        entries: Vec<String>,
    },
    Button {
        label: String,
        action_id: String,
    },
    Input {
        placeholder: String,
        action_id: String,
        #[serde(default)]
        value: String,
    },
    Select {
        action_id: String,
        options: Vec<SelectOption>,
        selected: Option<String>,
        placeholder: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabItem {
    pub id: String,
    pub label: String,
    pub children: Vec<UiNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectOption {
    pub value: String,
    pub label: String,
}
