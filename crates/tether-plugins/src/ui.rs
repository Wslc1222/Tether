//! 纯 GPUI 声明式 UI 原语、槽位、微位与模态表单定义。
use std::num::NonZeroU8;

use crate::manifest::SettingFieldSpec;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionNotificationRoute {
    pub session_id: String,
    pub action_id: String,
    pub payload: Option<Value>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub subtitle: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffCommand {
    Save,
    Discard,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiffTarget {
    pub diff_action: DiffCommand,
    pub diff_key: String,
}

fn deserialize_diff_target<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<DiffTarget>, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fields {
        #[serde(default, deserialize_with = "deserialize_some")]
        diff_action: Option<DiffCommand>,
        #[serde(default, deserialize_with = "deserialize_some")]
        diff_key: Option<String>,
    }
    let fields = Fields::deserialize(deserializer)?;
    match (fields.diff_action, fields.diff_key) {
        (None, None) => Ok(None),
        (Some(diff_action), Some(diff_key)) => Ok(Some(DiffTarget {
            diff_action,
            diff_key,
        })),
        _ => Err(serde::de::Error::custom(
            "button.diff_action 与 diff_key 必须同时提供",
        )),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuItem {
    pub label: String,
    pub action_id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

mod chat;
pub use chat::{
    ChatAction, ChatActionsVisibility, ChatApprovalOption, ChatComposer, ChatContentFormat,
    ChatControl, ChatMessage, ChatMessageAppearance, ChatMessageBadge, ChatMessageImage,
    ChatMessageQuote, ChatMessageRole, ChatMessageSender, ChatMessageTone, ChatMessageTone as Tone,
    ChatMinimapItem, ChatProcessGroup, ChatProcessItem, ChatQueue, ChatQueueItem, ChatReply,
    ChatSessionTurnRef, ChatTimeline, ChatTimelinePresentation,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSlot {
    LeftSidebar,
    MainView,
    MainHeader,
    CommandTab,
    Popover,
    RightPanel,
    SettingsSection,
    Modal,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModalSize {
    Sm,
    #[default]
    Md,
    Lg,
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetCommandTabParams {
    pub open: bool,
    pub title: Option<String>,
    pub icon: Option<String>,
    pub badge: Option<String>,
    #[serde(default, deserialize_with = "deserialize_badge_tone")]
    pub badge_tone: Option<String>,
    pub focus: Option<bool>,
}

fn deserialize_badge_tone<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<String>, D::Error> {
    let tone = Option::<String>::deserialize(de)?;
    if tone.as_deref().is_some_and(|tone| !valid_tab_tone(tone)) {
        return Err(serde::de::Error::custom("command_tab 角标颜色无效"));
    }
    Ok(tone)
}

fn valid_tab_tone(tone: &str) -> bool {
    matches!(
        tone,
        "info" | "warning" | "success" | "danger" | "accent" | "muted"
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetModalParams {
    pub open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<ModalSize>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RightPanelMode {
    #[default]
    Overlay,
    Docked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetRightPanelParams {
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub role: Option<RightPanelRole>,
    pub open: bool,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub mode: Option<RightPanelMode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RightPanelRole {
    Panel,
    Inspector,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetPopoverParams {
    pub open: bool,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub action_id: Option<String>,
}

pub(crate) fn deserialize_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BadgeState {
    #[serde(default)]
    pub dot: bool,
    #[serde(default)]
    pub count: u64,
}

impl BadgeState {
    pub fn is_empty(&self) -> bool {
        !self.dot && self.count == 0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusItem {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub active: bool,
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub popover_trigger: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
    #[serde(default)]
    pub selected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompletionTrigger {
    pub trigger: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub items: Vec<CompletionItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompletionItem {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
}

/// 插件输入框和核心提示 RPC 共用的图片参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptImage {
    pub media_type: String,
    pub data_base64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ImageRadius {
    Pixels(f32),
    Named(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiEntrance {
    None,
    Fade,
    SlideUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressVariant {
    Bar,
    Circle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TabStripItem {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dot_tone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dot_pulse: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_tone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_tooltip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TabStrip {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub items: Vec<TabStripItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_id: Option<String>,
    pub select_action_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rename_action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_action_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_tooltip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_payload: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grow: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_max_width: Option<f32>,
}

impl TabStrip {
    pub fn validate(&self) -> Result<(), &'static str> {
        if std::iter::once(&self.select_action_id)
            .chain(self.close_action_id.iter())
            .chain(self.rename_action_id.iter())
            .chain(self.add_action_id.iter())
            .any(|action| action.trim().is_empty())
        {
            return Err("tab_strip 动作 ID 不能为空");
        }
        if self
            .tab_max_width
            .is_some_and(|width| !(80.0..=480.0).contains(&width))
        {
            return Err("tab_strip.tab_max_width 必须在 80 到 480 之间");
        }
        let mut ids = std::collections::HashSet::new();
        for item in &self.items {
            if item.id.trim().is_empty() || !ids.insert(&item.id) {
                return Err("tab_strip 标签 ID 不能为空或重复");
            }
            for tone in item.dot_tone.iter().chain(&item.badge_tone) {
                if !valid_tab_tone(tone) {
                    return Err("tab_strip 状态点或角标颜色无效");
                }
            }
        }
        Ok(())
    }
}

fn deserialize_tab_strip<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Box<TabStrip>, D::Error> {
    let strip = Box::<TabStrip>::deserialize(deserializer)?;
    strip.validate().map_err(serde::de::Error::custom)?;
    Ok(strip)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffEditorMode {
    #[default]
    Split,
    Unified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffEditorSyncMode {
    #[default]
    Auto,
    SaveAck,
    Reset,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiffEditor {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(deserialize_with = "diff_path")]
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub original: String,
    pub modified: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<DiffEditorMode>,
    #[serde(default)]
    pub sync_mode: DiffEditorSyncMode,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub soft_wrap: bool,
    #[serde(default = "diff_grow")]
    pub grow: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub save_action_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change_action_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

fn diff_grow() -> bool {
    true
}

fn diff_path<'de, D: serde::Deserializer<'de>>(de: D) -> Result<String, D::Error> {
    let path = String::deserialize(de)?;
    if path.trim().is_empty() {
        return Err(serde::de::Error::custom("diff_editor.path 不能为空"));
    }
    Ok(path)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiNode {
    /// 通用弹性容器（参考 ChatKit Box），支持层级表面、内边距、圆角、对齐、尺寸与点击事件。
    Box {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reveal_on_hover: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enter: Option<UiEntrance>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        visible: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        children: Vec<UiNode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<String>,
        /// `primary` 使用高对比主题表面并设置继承的前景色。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        surface: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        padding: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        padding_x: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        padding_y: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        border: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        accent_bar: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        align: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        justify: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wrap: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grow: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fit_content: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_width: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_width: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_height: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_height: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        right_panel_trigger: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        popover_trigger: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tooltip: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drag_type: Option<String>,
        #[serde(
            default,
            deserialize_with = "deserialize_drag_payload",
            skip_serializing_if = "Option::is_none"
        )]
        drag_payload: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drop_accept: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drop_action_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drop_payload: Option<Value>,
    },
    Row {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        reveal_on_hover: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        children: Vec<UiNode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        align: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        justify: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wrap: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grow: Option<bool>,
    },
    Column {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        children: Vec<UiNode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        align: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        justify: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grow: Option<bool>,
    },
    Grid {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(deserialize_with = "grid_columns")]
        columns: u8,
        children: Vec<UiNode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_column_width: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grow: Option<bool>,
    },
    Scroll {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_height: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grow: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stick_to_bottom: Option<bool>,
        children: Vec<UiNode>,
    },
    Collapsible {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        title: String,
        #[serde(default)]
        default_open: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        badge: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        children: Vec<UiNode>,
    },
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        items: Vec<ListItem>,
    },
    Card {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enter: Option<UiEntrance>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        visible: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        surface: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        padding: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        border: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
        children: Vec<UiNode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tooltip: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drag_type: Option<String>,
        #[serde(
            default,
            deserialize_with = "deserialize_drag_payload",
            skip_serializing_if = "Option::is_none"
        )]
        drag_payload: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drop_accept: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drop_action_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        drop_payload: Option<Value>,
    },
    Section {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enter: Option<UiEntrance>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        visible: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        surface: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        badge: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        padding: Option<String>,
        children: Vec<UiNode>,
    },
    Tabs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        tabs: Vec<TabItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active_tab: Option<String>,
    },
    Divider {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        orientation: Option<String>,
    },
    ContextActions {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
    },
    Spacer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<String>,
    },
    Text {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shimmer: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        truncate: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        align: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_lines: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selectable: Option<bool>,
    },
    Badge {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pulse: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dot: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tooltip: Option<String>,
    },
    Dot {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pulse: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<f32>,
    },
    Icon {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<f32>,
    },
    Alert {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enter: Option<UiEntrance>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        visible: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        banner: Option<bool>,
    },
    Avatar {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        overlap: Option<bool>,
    },
    Skeleton {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lines: Option<NonZeroU8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secondary: Option<bool>,
    },
    Spinner {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<String>,
    },
    Kbd {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        keys: String,
    },
    Link {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
    },
    Stat {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        label: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
    },
    Progress {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        variant: Option<ProgressVariant>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "progress_value"
        )]
        value: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "progress_color"
        )]
        color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tooltip: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "progress_size"
        )]
        size: Option<String>,
    },
    KeyValue {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        items: Vec<KeyValueItem>,
    },
    Image {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        media_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_base64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_width: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_height: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<ImageRadius>,
    },
    Markdown {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        content: String,
    },
    Code {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
    },
    Table {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    LogList {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        entries: Vec<String>,
    },
    EmptyState {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    Button {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        menu_items: Vec<MenuItem>,
        #[serde(flatten, deserialize_with = "deserialize_diff_target")]
        diff: Option<DiffTarget>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        label: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        full_width: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_input_keys: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        right_panel_trigger: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        popover_trigger: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon_only: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tooltip: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pick_images_for_key: Option<String>,
    },
    Checkbox {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        label: String,
        checked: bool,
        action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disabled: Option<bool>,
    },
    Input {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        value: String,
        action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grow: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<f32>,
    },
    Textarea {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        value: String,
        action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rows: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_rows: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        borderless: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        submit_on_enter: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        emit_on_change: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        completions: Option<Vec<CompletionTrigger>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allow_images: Option<bool>,
    },
    DiffEditor(DiffEditor),
    ChatComposer(ChatComposer),
    ChatMessage(Box<ChatMessage>),
    ChatTimeline(Box<ChatTimeline>),
    Select {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        action_id: String,
        options: Vec<SelectOption>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
    },
    Switch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        label: String,
        checked: bool,
        action_id: String,
    },
    Segmented {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        options: Vec<SelectOption>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selected: Option<String>,
        action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        full_width: Option<bool>,
    },
    TabStrip(#[serde(deserialize_with = "deserialize_tab_strip")] Box<TabStrip>),
    ModelPicker {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        action_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        runner_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thinking_level: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        service_tier: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allow_runner_switch: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allow_default: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        full_width: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        placeholder: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        payload: Option<Value>,
    },
}

impl UiNode {
    pub fn key(&self) -> Option<&str> {
        match self {
            Self::TabStrip(strip) => strip.key.as_deref(),
            Self::DiffEditor(editor) => editor.key.as_deref(),
            Self::ChatComposer(composer) => composer.key.as_deref(),
            Self::ChatMessage(message) => message.key.as_deref(),
            Self::ChatTimeline(timeline) => timeline.key.as_deref(),
            Self::Box { key, .. }
            | Self::Row { key, .. }
            | Self::Column { key, .. }
            | Self::Grid { key, .. }
            | Self::Scroll { key, .. }
            | Self::Collapsible { key, .. }
            | Self::List { key, .. }
            | Self::Card { key, .. }
            | Self::Section { key, .. }
            | Self::Tabs { key, .. }
            | Self::Divider { key, .. }
            | Self::ContextActions { key }
            | Self::Spacer { key, .. }
            | Self::Text { key, .. }
            | Self::Badge { key, .. }
            | Self::Dot { key, .. }
            | Self::Icon { key, .. }
            | Self::Alert { key, .. }
            | Self::Avatar { key, .. }
            | Self::Skeleton { key, .. }
            | Self::Spinner { key, .. }
            | Self::Kbd { key, .. }
            | Self::Link { key, .. }
            | Self::Stat { key, .. }
            | Self::Progress { key, .. }
            | Self::KeyValue { key, .. }
            | Self::Image { key, .. }
            | Self::Markdown { key, .. }
            | Self::Code { key, .. }
            | Self::Table { key, .. }
            | Self::LogList { key, .. }
            | Self::EmptyState { key, .. }
            | Self::Button { key, .. }
            | Self::Checkbox { key, .. }
            | Self::Input { key, .. }
            | Self::Textarea { key, .. }
            | Self::Select { key, .. }
            | Self::Switch { key, .. }
            | Self::Segmented { key, .. }
            | Self::ModelPicker { key, .. } => key.as_deref(),
        }
    }

    /// 遍历整棵声明树，包括暂未显示的标签页、折叠内容及控制卡插槽。
    pub fn visit(&self, visitor: &mut impl FnMut(&UiNode)) {
        visitor(self);
        match self {
            Self::Box { children, .. }
            | Self::Row { children, .. }
            | Self::Column { children, .. }
            | Self::Grid { children, .. }
            | Self::Scroll { children, .. }
            | Self::Collapsible { children, .. }
            | Self::Card { children, .. }
            | Self::Section { children, .. } => {
                for child in children {
                    child.visit(visitor);
                }
            }
            Self::Tabs { tabs, .. } => {
                for child in tabs.iter().flat_map(|tab| &tab.children) {
                    child.visit(visitor);
                }
            }
            Self::ChatTimeline(timeline) => {
                for child in timeline
                    .header
                    .iter()
                    .chain(&timeline.items)
                    .chain(&timeline.footer)
                    .chain(timeline.empty_state.as_deref())
                {
                    child.visit(visitor);
                }
            }
            Self::ChatMessage(message) => {
                for child in message.actions.iter().chain(&message.tags) {
                    child.visit(visitor);
                }
            }
            Self::ChatComposer(composer) => {
                for child in composer
                    .controls
                    .iter()
                    .flat_map(ChatControl::extra_actions)
                    .chain(&composer.leading_actions)
                    .chain(&composer.trailing_actions)
                    .chain(composer.footer.as_deref())
                {
                    child.visit(visitor);
                }
            }
            _ => {}
        }
    }

    /// 按 key 在树中定位并局部替换节点，返回是否命中。
    pub fn patch_by_key(&mut self, target_key: &str, replacement: UiNode) -> bool {
        let Some(node) = self.find_by_key_mut(target_key) else {
            return false;
        };
        *node = replacement;
        true
    }

    pub(crate) fn find_by_key_mut(&mut self, target_key: &str) -> Option<&mut UiNode> {
        if self.key() == Some(target_key) {
            return Some(self);
        }
        match self {
            Self::Box { children, .. }
            | Self::Row { children, .. }
            | Self::Column { children, .. }
            | Self::Grid { children, .. }
            | Self::Scroll { children, .. }
            | Self::Collapsible { children, .. }
            | Self::Card { children, .. }
            | Self::Section { children, .. } => children
                .iter_mut()
                .find_map(|node| node.find_by_key_mut(target_key)),
            Self::Tabs { tabs, .. } => tabs
                .iter_mut()
                .flat_map(|tab| &mut tab.children)
                .find_map(|node| node.find_by_key_mut(target_key)),
            Self::ChatTimeline(timeline) => timeline
                .header
                .iter_mut()
                .chain(&mut timeline.items)
                .chain(&mut timeline.footer)
                .chain(timeline.empty_state.as_deref_mut())
                .find_map(|child| child.find_by_key_mut(target_key)),
            Self::ChatMessage(message) => message
                .actions
                .iter_mut()
                .chain(&mut message.tags)
                .find_map(|node| node.find_by_key_mut(target_key)),
            Self::ChatComposer(composer) => composer
                .controls
                .iter_mut()
                .flat_map(ChatControl::extra_actions_mut)
                .chain(&mut composer.leading_actions)
                .chain(&mut composer.trailing_actions)
                .chain(composer.footer.as_deref_mut())
                .find_map(|node| node.find_by_key_mut(target_key)),
            _ => None,
        }
    }
}

fn deserialize_drag_payload<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

fn progress_value<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<f64>, D::Error> {
    let value = Option::<f64>::deserialize(deserializer)?;
    if value.is_some_and(|v| !v.is_finite() || !(0.0..=1.0).contains(&v)) {
        return Err(serde::de::Error::custom(
            "progress.value 必须是 0 到 1 之间的有限数值",
        ));
    }
    Ok(value)
}

fn progress_color<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let color = Option::<String>::deserialize(deserializer)?;
    if let Some(value) = &color {
        if !value
            .strip_prefix('#')
            .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|c| c.is_ascii_hexdigit()))
        {
            return Err(serde::de::Error::custom("progress.color 必须为 #RRGGBB"));
        }
    }
    Ok(color)
}

fn progress_size<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let size = Option::<String>::deserialize(deserializer)?;
    if !matches!(size.as_deref(), None | Some("sm" | "md")) {
        return Err(serde::de::Error::custom("progress.size 必须为 sm 或 md"));
    }
    Ok(size)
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogSpec {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_label: Option<String>,
    #[serde(default)]
    pub fields: Vec<SettingFieldSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RichBlockOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub node: UiNode,
}
