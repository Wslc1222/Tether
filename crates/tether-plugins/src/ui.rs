//! 纯 GPUI 声明式 UI 原语、槽位、微位与模态表单定义。
use std::num::NonZeroU8;

use crate::manifest::SettingFieldSpec;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionNotificationEvent {
    Completed,
    Failed,
    Question,
    Approval,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionNotificationRoute {
    pub session_id: String,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub request_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub action_id: Option<String>,
    pub payload: Option<Value>,
    #[serde(default, deserialize_with = "deserialize_some")]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub suppress_events: Vec<SessionNotificationEvent>,
    #[serde(default)]
    pub suppress_when_view_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffCommand {
    Save,
    Discard,
    NextHunk,
    PrevHunk,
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
    ChatAction, ChatActionsVisibility, ChatApprovalOption, ChatCardTint, ChatComposer,
    ChatComposerSurface, ChatContentFormat, ChatControl, ChatMessage, ChatMessageAppearance,
    ChatMessageBadge, ChatMessageBlock, ChatMessageImage, ChatMessageQuote, ChatMessageRole,
    ChatMessageSender, ChatMessageSurface, ChatMessageTone, ChatMessageTone as Tone,
    ChatMinimapItem, ChatPlanEntry, ChatPlanPriority, ChatPlanStatus, ChatProcessGroup,
    ChatProcessItem, ChatQueue, ChatQueueItem, ChatReply, ChatSessionTurnRef, ChatTimeline,
    ChatTimelinePresentation, TurnStreamPart,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSlot {
    LeftSidebar,
    MainView,
    MainHeader,
    HeaderTools,
    CommandTab,
    Popover,
    RightPanel,
    SettingsSection,
    Modal,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceMode {
    #[default]
    Card,
    Panel,
    Tab,
}

impl SurfaceMode {
    pub fn slot(self) -> PluginSlot {
        match self {
            Self::Card => PluginSlot::Popover,
            Self::Panel => PluginSlot::RightPanel,
            Self::Tab => PluginSlot::CommandTab,
        }
    }

    pub fn kind(self) -> &'static str {
        self.kind_in(self.slot())
    }

    pub fn kind_in(self, slot: PluginSlot) -> &'static str {
        match self {
            Self::Tab if slot == PluginSlot::Modal => "modal",
            Self::Card => "popover",
            Self::Panel => "right_panel",
            Self::Tab => "command_tab",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetSurfaceParams {
    pub open: bool,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub entry_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub mode: Option<SurfaceMode>,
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
    #[serde(
        default,
        deserialize_with = "deserialize_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub target_view: Option<TabTargetView>,
    pub open: bool,
    pub title: Option<String>,
    pub icon: Option<String>,
    pub badge: Option<String>,
    #[serde(default, deserialize_with = "deserialize_badge_tone")]
    pub badge_tone: Option<String>,
    pub focus: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabTargetView {
    Command,
    Current,
}

fn deserialize_badge_tone<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<String>, D::Error> {
    let tone = Option::<String>::deserialize(de)?;
    if tone.as_deref().is_some_and(|tone| !valid_tab_tone(tone)) {
        return Err(serde::de::Error::custom("角标颜色无效"));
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
    #[serde(
        default,
        deserialize_with = "deserialize_badge_tone",
        skip_serializing_if = "Option::is_none"
    )]
    pub tone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltip: Option<String>,
}

impl BadgeState {
    pub fn is_empty(&self) -> bool {
        !self.dot && self.count == 0 && self.tooltip.is_none()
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AvatarShape {
    Circle,
    Squircle,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AvatarVariant {
    #[default]
    Face,
    Bauhaus,
    Pixel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AvatarSize {
    Xs,
    Sm,
    Md,
    Lg,
    #[serde(untagged)]
    Pixels(u8),
}

impl<'de> Deserialize<'de> for AvatarSize {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // 只接受标量，避免枚举默认反序列化同时接受 {"xs": null}。
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Size {
            Named(String),
            Pixels(u8),
        }
        match Size::deserialize(deserializer)? {
            Size::Pixels(n @ 18..=96) => Ok(Self::Pixels(n)),
            Size::Pixels(_) => Err(serde::de::Error::custom("头像尺寸必须为 18 到 96 的整数")),
            Size::Named(name) => match name.as_str() {
                "xs" => Ok(Self::Xs),
                "sm" => Ok(Self::Sm),
                "md" => Ok(Self::Md),
                "lg" => Ok(Self::Lg),
                _ => Err(serde::de::Error::unknown_variant(
                    &name,
                    &["xs", "sm", "md", "lg"],
                )),
            },
        }
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_shape: Option<AvatarShape>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_src: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_seed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_variant: Option<AvatarVariant>,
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
    pub reorder_action_id: Option<String>,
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
            .chain(self.reorder_action_id.iter())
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

/// 在协议边界统一检查有限数与闭区间，包括超出 f32 表示范围的输入。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "f64")]
pub struct Bounded<const MIN: i32, const MAX: i32>(pub f32);

impl<const MIN: i32, const MAX: i32> TryFrom<f64> for Bounded<MIN, MAX> {
    type Error = String;
    fn try_from(value: f64) -> Result<Self, String> {
        if !(f64::from(MIN)..=f64::from(MAX)).contains(&value) {
            return Err(format!("必须为 {MIN} 到 {MAX} 之间的有限数值"));
        }
        Ok(Self(value as f32))
    }
}

pub type Dimension = Bounded<1, 4096>;
pub type LengthPx = Bounded<0, 4096>;
pub type Coordinate = Bounded<-4096, 4096>;
pub type Fraction = Bounded<0, 1>;
pub type Angle = Bounded<-360, 360>;
pub type VectorPoint = [Coordinate; 2];

fn bounded_list<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>, const MIN: usize>(
    de: D,
) -> Result<Vec<T>, D::Error> {
    let items = Vec::<T>::deserialize(de)?;
    if !(MIN..=256).contains(&items.len()) {
        return Err(serde::de::Error::custom(format!(
            "元素数量必须在 {MIN} 到 256 之间"
        )));
    }
    Ok(items)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ColorToken {
    #[serde(rename = "$canvas")]
    Canvas,
    #[serde(rename = "$surface.island")]
    SurfaceIsland,
    #[serde(rename = "$surface.elevated")]
    SurfaceElevated,
    #[serde(rename = "$surface.inset")]
    SurfaceInset,
    #[serde(rename = "$surface.soft")]
    SurfaceSoft,
    #[serde(rename = "$tint.soft")]
    TintSoft,
    #[serde(rename = "$tint.selected")]
    TintSelected,
    #[serde(rename = "$accent")]
    Accent,
    #[serde(rename = "$accent.fg")]
    AccentFg,
    #[serde(rename = "$accent.text")]
    AccentText,
    #[serde(rename = "$border.hairline")]
    BorderHairline,
    #[serde(rename = "$border.highlight")]
    BorderHighlight,
    #[serde(rename = "$text.primary")]
    TextPrimary,
    #[serde(rename = "$text.secondary")]
    TextSecondary,
    #[serde(rename = "$status.ok")]
    StatusOk,
    #[serde(rename = "$status.warning")]
    StatusWarning,
    #[serde(rename = "$status.error")]
    StatusError,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HexColor(pub u32);

impl TryFrom<String> for HexColor {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let error = "颜色必须为 #RRGGBB 或 #RRGGBBAA";
        let digits = value
            .strip_prefix('#')
            .filter(|s| matches!(s.len(), 6 | 8) && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or(error)?;
        let n = u32::from_str_radix(digits, 16).map_err(|_| error)?;
        Ok(Self(if digits.len() == 6 { (n << 8) | 255 } else { n }))
    }
}
impl From<HexColor> for String {
    fn from(value: HexColor) -> Self {
        if value.0 & 255 == 255 {
            format!("#{:06X}", value.0 >> 8)
        } else {
            format!("#{:08X}", value.0)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ColorRef {
    Token(ColorToken),
    Pair { light: HexColor, dark: HexColor },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Insets<T> {
    All(T),
    Axes([T; 2]),
    Edges([T; 4]),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Radius {
    All(LengthPx),
    Corners([LengthPx; 4]),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodePosition {
    Relative,
    Absolute,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeOverflow {
    Visible,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeElevation {
    None,
    Card,
    Raised,
    Floating,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionDuration {
    Fast,
    Normal,
    Slow,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionEasing {
    Ease,
    Spring,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeTransition {
    pub duration: TransitionDuration,
    pub easing: TransitionEasing,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gradient {
    pub from: ColorRef,
    pub to: ColorRef,
    pub angle_deg: Angle,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InteractionStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<ColorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_color: Option<ColorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<ColorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation: Option<NodeElevation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translate_x: Option<Coordinate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translate_y: Option<Coordinate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<Fraction>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding: Option<Insets<LengthPx>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin: Option<Insets<Coordinate>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap: Option<LengthPx>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<LengthPx>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<LengthPx>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_width: Option<LengthPx>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_height: Option<LengthPx>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_width: Option<LengthPx>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height: Option<LengthPx>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flex_grow: Option<Bounded<0, 100>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flex_shrink: Option<Bounded<0, 100>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<NodePosition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<Coordinate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<Coordinate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom: Option<Coordinate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Coordinate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overflow: Option<NodeOverflow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<ColorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_color: Option<ColorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<ColorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient: Option<Gradient>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation: Option<NodeElevation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radius: Option<Radius>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_width: Option<Bounded<0, 128>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inner_highlight: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<Fraction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hover: Option<Box<InteractionStyle>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active: Option<Box<InteractionStyle>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<NodeTransition>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BarSegment {
    pub value: Bounded<0, 1000000000>,
    pub color: ColorRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BarGroup {
    pub label: String,
    #[serde(deserialize_with = "bounded_list::<_,_,1>")]
    pub series: Vec<BarSegment>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeterItem {
    pub title: String,
    pub value: Fraction,
    pub color: ColorRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "variant", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChartData {
    Ring {
        value: Fraction,
        color: ColorRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ring_width: Option<Bounded<1, 128>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<Dimension>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
    },
    Bar {
        #[serde(deserialize_with = "bar_groups")]
        groups: Vec<BarGroup>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stacked: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<Dimension>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_value: Option<Bounded<1, 1000000000>>,
    },
    Sparkline {
        #[serde(deserialize_with = "bounded_list::<_,_,2>")]
        points: Vec<Bounded<-1000000000, 1000000000>>,
        color: ColorRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<Dimension>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        area: Option<bool>,
    },
    Meter {
        #[serde(deserialize_with = "bounded_list::<_,_,1>")]
        items: Vec<MeterItem>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chart {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_style: Option<NodeStyle>,
    #[serde(flatten)]
    pub data: ChartData,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum VectorShape {
    Rect {
        x: Coordinate,
        y: Coordinate,
        width: Dimension,
        height: Dimension,
    },
    RoundRect {
        x: Coordinate,
        y: Coordinate,
        width: Dimension,
        height: Dimension,
        radius: LengthPx,
    },
    Circle {
        cx: Coordinate,
        cy: Coordinate,
        r: Dimension,
    },
    Arc {
        cx: Coordinate,
        cy: Coordinate,
        r: Dimension,
        start_deg: Angle,
        end_deg: Angle,
    },
    Line {
        x1: Coordinate,
        y1: Coordinate,
        x2: Coordinate,
        y2: Coordinate,
    },
    Polyline {
        #[serde(deserialize_with = "bounded_list::<_,_,2>")]
        points: Vec<VectorPoint>,
    },
    Polygon {
        #[serde(deserialize_with = "bounded_list::<_,_,3>")]
        points: Vec<VectorPoint>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VectorCommand {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<ColorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<ColorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_width: Option<Bounded<0, 128>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<Fraction>,
    #[serde(flatten)]
    pub shape: VectorShape,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vector {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_style: Option<NodeStyle>,
    pub width: Dimension,
    pub height: Dimension,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_box: Option<(Coordinate, Coordinate, Dimension, Dimension)>,
    #[serde(deserialize_with = "vector_commands")]
    pub commands: Vec<VectorCommand>,
}

// 多组数据与多条路径共用一个节点预算，避免两个嵌套数组放大绘制量。
fn bar_groups<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Vec<BarGroup>, D::Error> {
    let groups = bounded_list::<_, BarGroup, 1>(de)?;
    if groups.iter().map(|g| g.series.len()).sum::<usize>() > 256 {
        return Err(serde::de::Error::custom("bar 各组数据点合计不能超过 256"));
    }
    Ok(groups)
}

fn vector_commands<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Vec<VectorCommand>, D::Error> {
    let commands = bounded_list::<_, VectorCommand, 0>(de)?;
    let points = commands
        .iter()
        .map(|cmd| match &cmd.shape {
            VectorShape::Polyline { points } | VectorShape::Polygon { points } => points.len(),
            _ => 0,
        })
        .sum::<usize>();
    if points > 256 {
        return Err(serde::de::Error::custom(
            "vector 各路径 points 合计不能超过 256",
        ));
    }
    Ok(commands)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum UiNode {
    Chart(Box<Chart>),
    Vector(Box<Vector>),
    /// 通用弹性容器（参考 ChatKit Box），支持层级表面、内边距、圆角、对齐、尺寸与点击事件。
    Box {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_style: Option<NodeStyle>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_style: Option<NodeStyle>,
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
        node_style: Option<NodeStyle>,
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
        node_style: Option<NodeStyle>,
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
        node_style: Option<NodeStyle>,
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
        node_style: Option<NodeStyle>,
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
        node_style: Option<NodeStyle>,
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
        node_style: Option<NodeStyle>,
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
        size: Option<AvatarSize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shape: Option<AvatarShape>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        src: Option<std::path::PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        variant: Option<AvatarVariant>,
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
        node_style: Option<NodeStyle>,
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
        node_style: Option<NodeStyle>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_style: Option<NodeStyle>,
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
    pub fn node_style(&self) -> Option<&NodeStyle> {
        match self {
            Self::Chart(chart) => chart.node_style.as_ref(),
            Self::Vector(vector) => vector.node_style.as_ref(),
            Self::Box { node_style, .. }
            | Self::Row { node_style, .. }
            | Self::Column { node_style, .. }
            | Self::Grid { node_style, .. }
            | Self::Card { node_style, .. }
            | Self::Section { node_style, .. }
            | Self::Text { node_style, .. }
            | Self::Badge { node_style, .. }
            | Self::Button { node_style, .. }
            | Self::Stat { node_style, .. }
            | Self::Progress { node_style, .. } => node_style.as_ref(),
            _ => None,
        }
    }

    pub fn key(&self) -> Option<&str> {
        match self {
            Self::Chart(chart) => chart.key.as_deref(),
            Self::Vector(vector) => vector.key.as_deref(),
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
        self.walk(false, &mut |node, _| {
            visitor(node);
            true
        });
    }

    fn walk<'a>(&'a self, custom: bool, visitor: &mut impl FnMut(&'a UiNode, bool) -> bool) {
        if !visitor(self, custom) {
            return;
        }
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
                    child.walk(custom, visitor);
                }
            }
            Self::Tabs { tabs, .. } => {
                for child in tabs.iter().flat_map(|tab| &tab.children) {
                    child.walk(custom, visitor);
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
                    child.walk(custom, visitor);
                }
            }
            Self::ChatMessage(message) => {
                for block in message.blocks.iter().flatten() {
                    if let ChatMessageBlock::Custom { node } = block {
                        node.walk(true, visitor);
                    }
                }
                for child in message.actions.iter().chain(&message.tags) {
                    child.walk(custom, visitor);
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
                    child.walk(custom, visitor);
                }
            }
            _ => {}
        }
    }

    /// 虚拟替换目标子树，使校验看到补丁生效后的祖先和兄弟节点，无需复制整页。
    /// 补丁仅作用于宿主已校验的槽位。返回 false 表示未命中，不触发写时复制。
    pub(crate) fn validate_render<'a>(
        &'a self,
        patch: Option<(&str, &'a UiNode)>,
    ) -> Result<bool, &'static str> {
        let mut error = None;
        let mut keys = std::collections::HashMap::new();
        let mut check = |node: &'a UiNode, custom: bool, incoming: bool| {
            if custom
                && !matches!(
                    node,
                    Self::Box { .. }
                        | Self::Row { .. }
                        | Self::Column { .. }
                        | Self::Grid { .. }
                        | Self::Card { .. }
                        | Self::Section { .. }
                        | Self::Collapsible { .. }
                        | Self::Text { .. }
                        | Self::Badge { .. }
                        | Self::Button { .. }
                        | Self::Icon { .. }
                        | Self::Avatar { .. }
                        | Self::Image { .. }
                        | Self::Dot { .. }
                        | Self::Divider { .. }
                        | Self::Progress { .. }
                        | Self::Stat { .. }
                        | Self::KeyValue { .. }
                        | Self::Select { .. }
                        | Self::Switch { .. }
                        | Self::Checkbox { .. }
                        | Self::Spacer { .. }
                        | Self::Spinner { .. }
                        | Self::Kbd { .. }
                        | Self::Link { .. }
                        | Self::Alert { .. }
                        | Self::Skeleton { .. }
                )
            {
                error = Some("chat_message custom 中不允许此节点");
                return false;
            }
            if let Some(key) = node.key() {
                if let Some(previous) = keys.insert(key, custom) {
                    if previous || custom {
                        error = Some("custom 节点 key 与视图内其他节点重复");
                    }
                }
            }
            if let Self::ChatMessage(m) = node {
                // 显式过程项不经过 Runner，仍须执行与消息块相同的预算检查。
                let groups =
                    m.process_groups
                        .iter()
                        .flatten()
                        .chain(m.blocks.iter().flatten().filter_map(|block| match block {
                            ChatMessageBlock::ProcessGroup { group, .. } => Some(group),
                            _ => None,
                        }));
                for item in groups.flat_map(|group| &group.items) {
                    if let ChatProcessItem::ToolCall {
                        content, locations, ..
                    } = item
                    {
                        if content.len() > 32
                            || locations.len() > 128
                            || content.iter().any(|part| match part {
                                tether_core::ToolCallContent::Text { text, .. } => {
                                    text.len() > 65536
                                }
                                tether_core::ToolCallContent::Diff {
                                    old_text,
                                    new_text,
                                    patch,
                                    ..
                                } => [old_text, new_text, patch]
                                    .into_iter()
                                    .flatten()
                                    .any(|s| s.len() > 65536),
                                tether_core::ToolCallContent::Terminal { output, .. } => {
                                    output.len() > 32768
                                }
                            })
                            // 旧工具项只含值字段，子树替换无法更改它的序列化结果。
                            // 新树和补丁内的每个工具项仍按原始 JSON 字节上限校验。
                            || (incoming && (!content.is_empty() || !locations.is_empty())
                                && serde_json::to_vec(item).unwrap().len() > 131072)
                        {
                            error = Some("显式工具调用超过载荷预算");
                        }
                    }
                }
                if let Some(blocks) = &m.blocks {
                    if m.content.is_some()
                        || m.content_format.is_some()
                        || m.reply_to.is_some()
                        || m.process_groups.is_some()
                        || m.changed_files.is_some()
                        || !m.images.is_empty()
                        || m.status_detail.is_some()
                        || m.status_tone.is_some()
                    {
                        error = Some(
                            "chat_message.blocks 与旧正文、引用、过程、文件、图片和状态字段互斥",
                        );
                    }
                    let mut block_keys = std::collections::HashSet::new();
                    for block in blocks {
                        if let Some(key) = block.kind_and_key().1 {
                            if !block_keys.insert(key) {
                                error = Some("chat_message.blocks 中的 key 重复");
                            }
                        }
                        match block {
                            ChatMessageBlock::Diff {
                                old_text,
                                new_text,
                                patch,
                                ..
                            } if [old_text, new_text, patch]
                                .into_iter()
                                .flatten()
                                .any(|s| s.len() > 65536) =>
                            {
                                error = Some("diff 单份文本超过 64 KiB")
                            }
                            ChatMessageBlock::Terminal { output, .. } if output.len() > 32768 => {
                                error = Some("terminal output 超过 32 KiB")
                            }
                            _ => {}
                        }
                    }
                }
            }
            error.is_none()
        };
        let mut pending = patch;
        self.walk(false, &mut |node, custom| {
            if let Some((key, replacement)) = pending {
                if node.key() == Some(key) {
                    pending = None;
                    replacement.walk(custom, &mut |node, custom| check(node, custom, true));
                    return false;
                }
            }
            check(node, custom, patch.is_none())
        });
        error.map_or(Ok(pending.is_none()), Err)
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
                .chain(
                    message
                        .blocks
                        .iter_mut()
                        .flatten()
                        .filter_map(|block| match block {
                            ChatMessageBlock::Custom { node } => Some(node.as_mut()),
                            _ => None,
                        }),
                )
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
