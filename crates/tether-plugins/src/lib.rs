//! 声明式 UI、子进程与主视图 WebView 的 v3 插件宿主。

use serde::{Deserialize, Serialize};
use tether_core::{
    PermissionMode, RunnerAccountInfo, RunnerInfo, Session, SessionOrigin, SessionStatus,
    SessionUsage, Workspace, WorkspaceGroup,
};

pub mod bridge;
mod core_rpc;
pub mod host;
pub mod manifest;
pub mod mcp;
pub mod rpc;
mod runner;
pub mod settings;
pub mod ui;

pub use bridge::{BridgeFuture, HostBridge, NoopHostBridge, PluginBotHook};
pub use host::{
    PluginChange, PluginHost, PluginHostError, PluginHostEvent, PluginLog, PluginSnapshot,
    PluginState, PluginWebViewEvent,
};
pub use manifest::{
    ActionScope, ActivationMode, ContextRequirement, HeaderActionMode, HeaderActionPlacement,
    HeaderActionSpec, MainLayout, MenuItemSpec, PluginBotFieldSpec, PluginBotSpec,
    PluginBotWebNotification, PluginBotWebPresentation, PluginDiscoveryIssue, PluginEntries,
    PluginManifest, PluginMcp, PluginMenus, PluginRunnerSpec, PluginWebViewSpec, PopoverSize,
    RailEntrySpec, RailTarget, SettingFieldSpec, SettingKind, SidebarMode,
};
pub use rpc::{RpcError, RpcFrame, RpcId};
pub use runner::{ControlResponse, PluginTurnEvent};
pub use ui::{
    BadgeState, DialogSpec, DiffEditor, DiffEditorMode, DiffEditorSyncMode, KeyValueItem, ListItem,
    ModalSize, PluginSlot, RichBlockOutput, RightPanelMode, RightPanelRole, SelectOption,
    SessionNotificationEvent, SessionNotificationRoute, SetCommandTabParams, SetModalParams,
    SetRightPanelParams, SetSurfaceParams, StatusItem, SurfaceMode, TabItem, TabStrip,
    TabStripItem, TabTargetView, UiNode,
};

pub const PROTOCOL_VERSION: u32 = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginTheme {
    #[default]
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginMotionMode {
    Crisp,
    #[default]
    Lively,
}

impl PluginMotionMode {
    pub fn from_reduced(reduce_motion: bool) -> Self {
        if reduce_motion {
            Self::Crisp
        } else {
            Self::Lively
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Crisp => "crisp",
            Self::Lively => "lively",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingWidth {
    #[default]
    Standard,
    Wide,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginAppearance {
    #[serde(default)]
    pub reading_width: ReadingWidth,
    pub theme_preference: ThemePreference,
    pub theme: PluginTheme,
    pub accent_hex: String,
    pub motion_mode: PluginMotionMode,
    pub reduce_motion: bool,
    pub tokens: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginAppState {
    pub theme: PluginTheme,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_view: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_session_id: Option<String>,
}

/// 业务焦点随视图变化，独立于键盘焦点和临时浮层。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FocusContext {
    pub view: String,
    pub workspace_id: Option<String>,
    pub session_id: Option<String>,
    #[serde(default)]
    pub runner_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileContext {
    pub view: String,
    pub workspace_id: Option<String>,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilePresentation {
    Inspector,
    Panel,
    Tab,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginSessionSummary {
    pub id: String,
    pub title: String,
    pub workspace_id: String,
    pub runner_id: String,
    pub origin: SessionOrigin,
    #[serde(default)]
    pub owner_plugin: Option<String>,
    #[serde(default, alias = "has_brain_prompt")]
    pub has_bot_prompt: bool,
    pub status: SessionStatus,
    pub external_session_id: Option<String>,
    pub model: Option<String>,
    pub thinking_level: Option<String>,
    #[serde(default)]
    pub service_tier: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    pub unread: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub last_attention_at_ms: Option<i64>,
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
            owner_plugin: session.owner_plugin,
            has_bot_prompt: session.has_bot_prompt,
            status: session.status,
            external_session_id: session.external_session_id,
            model: session.model,
            thinking_level: session.thinking_level,
            service_tier: session.service_tier,
            permission_mode: session.permission_mode,
            unread: session.unread,
            created_at_ms: session.created_at_ms,
            updated_at_ms: session.updated_at_ms,
            last_attention_at_ms: session.last_attention_at_ms,
            usage,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginSnapshotData {
    pub sessions: Vec<PluginSessionSummary>,
    pub runners: Vec<RunnerInfo>,
    pub accounts: Vec<RunnerAccountInfo>,
    pub workspaces: Vec<Workspace>,
    #[serde(default)]
    pub workspace_groups: Vec<WorkspaceGroup>,
}
