use crate::{
    ui::{PluginSlot, SelectOption, SetSurfaceParams, SurfaceMode},
    PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{btree_map::Entry, BTreeMap, BTreeSet},
    fs, io,
    path::{Component, Path, PathBuf},
};
use tether_core::bot_tools::ToolTarget;
pub(crate) use tether_core::session::is_valid_plugin_id as valid_id;
use tether_core::{RunnerSlashCommand, ServiceTierOption};
use thiserror::Error;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsSectionPosition {
    Top,
    #[default]
    Bottom,
}

/// 插件根目录 `plugin.toml` 清单定义（协议 v3，无权限限制）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub protocol_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    /// 可选启动命令；纯声明网页 Bot 或纯前端 WebView 插件可省略。
    pub entry: Option<String>,
    #[serde(default)]
    pub remote_surface: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webview: Option<PluginWebViewSpec>,
    pub description: Option<String>,
    pub icon: Option<String>,
    #[serde(default)]
    pub activation: ActivationMode,
    /// 省资源的事件订阅主题列表（如 sessions / usage / accounts / session_events / bots / *）。
    #[serde(default)]
    pub subscribe: Vec<String>,
    #[serde(default)]
    pub popover_size: PopoverSize,
    #[serde(default = "default_popover_header")]
    pub popover_header: bool,
    #[serde(default = "default_panel_header")]
    pub panel_header: bool,
    #[serde(default)]
    pub settings_section_position: SettingsSectionPosition,
    #[serde(default)]
    pub slots: Vec<PluginSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_panel_width: Option<u16>,
    #[serde(default)]
    pub entries: PluginEntries,
    #[serde(default)]
    pub menus: PluginMenus,
    #[serde(default)]
    pub rich_blocks: Vec<String>,
    #[serde(default)]
    pub file_handlers: Vec<FileHandlerSpec>,
    pub mcp: Option<PluginMcp>,
    #[serde(default)]
    pub runners: Vec<PluginRunnerSpec>,
    #[serde(default, alias = "brains")]
    pub bots: Vec<PluginBotSpec>,
    #[serde(default)]
    pub settings: Vec<SettingFieldSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginWebViewSpec {
    pub entry: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<PluginSlot>,
}

impl PluginWebViewSpec {
    pub fn effective_slots(&self) -> &[PluginSlot] {
        if self.slots.is_empty() {
            &[PluginSlot::MainView]
        } else {
            &self.slots
        }
    }
}

fn default_popover_header() -> bool {
    true
}

fn default_panel_header() -> bool {
    true
}

impl PluginManifest {
    pub fn resolve_surface(
        &self,
        request: &SetSurfaceParams,
    ) -> Result<&HeaderActionSpec, crate::RpcError> {
        self.resolve_surface_in_slot(request, None)
    }

    pub fn resolve_surface_in_slot(
        &self,
        request: &SetSurfaceParams,
        slot: Option<PluginSlot>,
    ) -> Result<&HeaderActionSpec, crate::RpcError> {
        let mut matching = self.entries.header_actions.iter().filter(|action| {
            request.entry_id.as_ref().is_none_or(|id| id == &action.id)
                && action.surface_modes(&self.slots).iter().any(|mode| {
                    request.mode.is_none_or(|m| m == *mode)
                        && slot.is_none_or(|slot| action.surface_slot(*mode) == slot)
                })
        });
        let entry = matching
            .next()
            .ok_or_else(|| crate::RpcError::invalid_params("未声明该入口或形态"))?;
        if matching.next().is_some() {
            return Err(crate::RpcError::invalid_params(
                "多个入口可用，请指定 entry_id",
            ));
        }
        Ok(entry)
    }

    pub fn webview_owns(&self, slot: PluginSlot) -> bool {
        self.webview
            .as_ref()
            .is_some_and(|spec| spec.effective_slots().contains(&slot))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileHandlerSpec {
    pub id: String,
    pub label: String,
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivationMode {
    #[default]
    Startup,
    OnDemand,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarMode {
    Plugin,
    #[default]
    Sessions,
    None,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MainLayout {
    #[default]
    Scroll,
    Fixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailTarget {
    MainView,
    RightPanel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RailEntrySpec {
    pub icon: String,
    pub label: String,
    pub target: RailTarget,
    #[serde(default)]
    pub sidebar_mode: Option<SidebarMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_layout: Option<MainLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_host_header: Option<bool>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub context_actions: bool,
}

impl<'de> Deserialize<'de> for RailEntrySpec {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Rail {
            icon: String,
            label: String,
            target: RailTarget,
            sidebar_mode: Option<SidebarMode>,
            main_layout: Option<MainLayout>,
            hide_host_header: Option<bool>,
            #[serde(default, deserialize_with = "crate::ui::deserialize_some")]
            context_actions: Option<bool>,
        }
        let rail = Rail::deserialize(de)?;
        if rail.target != RailTarget::MainView && rail.context_actions.is_some() {
            return Err(serde::de::Error::custom(
                "context_actions 仅适用于 main_view",
            ));
        }
        Ok(Self {
            icon: rail.icon,
            label: rail.label,
            target: rail.target,
            sidebar_mode: rail.sidebar_mode,
            main_layout: rail.main_layout,
            hide_host_header: rail.hide_host_header,
            context_actions: rail.context_actions.unwrap_or_default(),
        })
    }
}

impl RailEntrySpec {
    pub fn effective_sidebar_mode(&self, has_left_sidebar_slot: bool) -> SidebarMode {
        self.sidebar_mode.unwrap_or(if has_left_sidebar_slot {
            SidebarMode::Plugin
        } else {
            SidebarMode::Sessions
        })
    }

    pub fn effective_main_layout(&self) -> MainLayout {
        self.main_layout.unwrap_or_default()
    }

    pub fn hides_host_header(&self) -> bool {
        self.hide_host_header == Some(true)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginMenus {
    #[serde(default)]
    pub session: Vec<MenuItemSpec>,
    #[serde(default)]
    pub message: Vec<MenuItemSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuItemSpec {
    pub id: String,
    pub label: String,
    pub icon: Option<String>,
    #[serde(default)]
    pub requires_selection: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginMcp {
    #[serde(default = "default_mcp_targets")]
    pub targets: Vec<ToolTarget>,
}

fn default_mcp_targets() -> Vec<ToolTarget> {
    vec![ToolTarget::Bots, ToolTarget::Runners]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginRunnerSpec {
    pub id: String,
    pub display_name: Option<String>,
    #[serde(default)]
    pub models: Vec<String>,
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_display_names: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_tiers: Vec<ServiceTierOption>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_service_tiers: BTreeMap<String, Vec<ServiceTierOption>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_default_service_tiers: BTreeMap<String, String>,
    #[serde(default)]
    pub supports_images: bool,
    #[serde(default)]
    pub supports_account: bool,
    #[serde(default)]
    pub supports_steer: bool,
    #[serde(default)]
    pub supports_commands: bool,
    #[serde(default)]
    pub commands: Vec<RunnerSlashCommand>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginBotFieldSpec {
    pub id: String,
    pub label: String,
    #[serde(default = "default_bot_field_kind")]
    pub kind: String,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub required: bool,
    pub default: Option<String>,
}

fn default_bot_field_kind() -> String {
    "text".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginBotWebPresentation {
    pub route_prefix: Option<String>,
    #[serde(default)]
    pub excluded_routes: Vec<String>,
    pub target: String,
    pub content: String,
    #[serde(default)]
    pub required: Vec<String>,
    pub flush_overlay: Option<String>,
    pub collapse_variable: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginBotWebNotification {
    #[serde(default)]
    pub busy_selectors: Vec<String>,
    #[serde(default)]
    pub latest_message_selectors: Vec<String>,
    #[serde(default)]
    pub incoming_message_selectors: Vec<String>,
    #[serde(default)]
    pub outgoing_message_selectors: Vec<String>,
    #[serde(default)]
    pub message_container_selectors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginBotSpec {
    pub id: String,
    pub display_name: String,
    pub web_url: Option<String>,
    pub web_presentation: Option<PluginBotWebPresentation>,
    pub web_notification: Option<PluginBotWebNotification>,
    #[serde(default)]
    pub fields: Vec<PluginBotFieldSpec>,
    /// 若为 true，连接/断开交由插件进程通过 `bots.connect` / `bots.disconnect` 回调托管。
    #[serde(default)]
    pub managed: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PopoverSize {
    Sm,
    #[default]
    Md,
    Lg,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginEntries {
    pub rail: Option<RailEntrySpec>,
    #[serde(default)]
    pub composer_footer: bool,
    #[serde(default)]
    pub session_tags: bool,
    #[serde(default)]
    pub session_notifications: bool,
    #[serde(default)]
    pub turn_annotations: bool,
    #[serde(default)]
    pub header_actions: Vec<HeaderActionSpec>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeaderActionPlacement {
    #[default]
    Context,
    System,
}

impl HeaderActionPlacement {
    fn is_context(&self) -> bool {
        *self == Self::Context
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextRequirement {
    Workspace,
    Session,
    Runners,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionScope {
    ViewLocal,
    Context,
    Global,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullscreenMode {
    #[default]
    CommandTab,
    ModalFull,
}

#[derive(Debug, Clone, Serialize)]
pub struct HeaderActionSpec {
    pub id: String,
    pub icon: String,
    pub label: String,
    pub mode: HeaderActionMode,
    #[serde(default, skip_serializing_if = "HeaderActionPlacement::is_context")]
    pub placement: HeaderActionPlacement,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<ContextRequirement>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<ActionScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub views: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surfaces: Option<Vec<SurfaceMode>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_dock: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fullscreen_mode: Option<FullscreenMode>,
}

impl HeaderActionSpec {
    pub fn surface_slot(&self, mode: SurfaceMode) -> PluginSlot {
        if mode == SurfaceMode::Tab && self.fullscreen_mode == Some(FullscreenMode::ModalFull) {
            PluginSlot::Modal
        } else {
            mode.slot()
        }
    }

    pub fn surface_modes(&self, slots: &[PluginSlot]) -> Vec<SurfaceMode> {
        if let Some(modes) = &self.surfaces {
            return modes.clone();
        }
        [SurfaceMode::Card, SurfaceMode::Panel, SurfaceMode::Tab]
            .into_iter()
            .filter(|mode| {
                slots.contains(&self.surface_slot(*mode))
                    && match mode {
                        SurfaceMode::Card => self.mode == HeaderActionMode::Popover,
                        _ => self.placement != HeaderActionPlacement::System,
                    }
            })
            .collect()
    }

    pub fn explicit(&self) -> bool {
        self.scope.is_some() || self.views.is_some() || self.surfaces.is_some()
    }

    pub fn accepts_view(&self, manifest: &PluginManifest, view: &str, accepts_tools: bool) -> bool {
        if view == "bot_web"
            || self
                .views
                .as_ref()
                .is_some_and(|views| !views.iter().any(|v| v == view))
        {
            return false;
        }
        let local = view.strip_prefix("plugin:") == Some(manifest.id.as_str());
        match self.scope {
            Some(ActionScope::Global) => self.placement == HeaderActionPlacement::System,
            Some(ActionScope::ViewLocal) => local,
            None if self.placement == HeaderActionPlacement::System => true,
            None if manifest.slots.contains(&PluginSlot::MainView) && self.requires.is_empty() => {
                local
            }
            _ => view == "command" || (view.starts_with("plugin:") && accepts_tools),
        }
    }
}

impl<'de> Deserialize<'de> for HeaderActionSpec {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Action {
            id: String,
            icon: String,
            label: String,
            mode: HeaderActionMode,
            #[serde(default)]
            placement: HeaderActionPlacement,
            #[serde(default, deserialize_with = "crate::ui::deserialize_some")]
            requires: Option<Vec<ContextRequirement>>,
            #[serde(default, deserialize_with = "crate::ui::deserialize_some")]
            scope: Option<ActionScope>,
            #[serde(default, deserialize_with = "crate::ui::deserialize_some")]
            views: Option<Vec<String>>,
            #[serde(default, deserialize_with = "crate::ui::deserialize_some")]
            surfaces: Option<Vec<SurfaceMode>>,
            #[serde(default, deserialize_with = "crate::ui::deserialize_some")]
            auto_dock: Option<bool>,
            #[serde(default, deserialize_with = "crate::ui::deserialize_some")]
            fullscreen_mode: Option<FullscreenMode>,
        }
        let action = Action::deserialize(de)?;
        if action.placement == HeaderActionPlacement::System && action.requires.is_some() {
            return Err(serde::de::Error::custom("系统入口不能声明 requires"));
        }
        if action.scope == Some(ActionScope::Global)
            && action.placement != HeaderActionPlacement::System
        {
            return Err(serde::de::Error::custom("global 仅用于系统入口"));
        }
        if action.views.as_ref().is_some_and(|views| {
            views
                .iter()
                .enumerate()
                .any(|(i, v)| v.trim().is_empty() || views[..i].contains(v))
        }) {
            return Err(serde::de::Error::custom("views 视图名不能为空或重复"));
        }
        if action.surfaces.as_ref().is_some_and(|modes| {
            modes.is_empty()
                || modes.iter().enumerate().any(|(i, m)| {
                    modes[..i].contains(m)
                        || (action.placement == HeaderActionPlacement::System
                            && *m != SurfaceMode::Card)
                })
                || (action.mode == HeaderActionMode::Popover && !modes.contains(&SurfaceMode::Card))
        }) {
            return Err(serde::de::Error::custom(
                "surfaces 必须非空、无重复且与入口模式一致",
            ));
        }
        if action.fullscreen_mode == Some(FullscreenMode::ModalFull)
            && (action.scope != Some(ActionScope::ViewLocal)
                || !action
                    .surfaces
                    .as_ref()
                    .is_some_and(|m| m.contains(&SurfaceMode::Tab)))
        {
            return Err(serde::de::Error::custom(
                "modal_full 需要显式声明 view_local 和 tab",
            ));
        }
        let requires = action.requires.unwrap_or_default();
        if requires
            .iter()
            .enumerate()
            .any(|(i, item)| requires[..i].contains(item))
        {
            return Err(serde::de::Error::custom("requires 不可重复"));
        }
        Ok(Self {
            id: action.id,
            icon: action.icon,
            label: action.label,
            mode: action.mode,
            placement: action.placement,
            scope: action.scope,
            views: action.views,
            surfaces: action.surfaces,
            auto_dock: action.auto_dock,
            fullscreen_mode: action.fullscreen_mode,
            requires,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeaderActionMode {
    Action,
    Popover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingKind {
    Text,
    Textarea,
    Number,
    Boolean,
    Select,
    Runner,
    Workspace,
    #[serde(alias = "brain")]
    Bot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingFieldSpec {
    pub key: String,
    pub label: String,
    pub kind: SettingKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<SelectOption>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
}

impl SettingFieldSpec {
    pub(crate) fn accepts(&self, value: &Value) -> bool {
        match self.kind {
            SettingKind::Boolean => value.is_boolean(),
            SettingKind::Number => value.as_f64().is_some_and(|number| {
                number.is_finite()
                    && self.min.is_none_or(|min| number >= min)
                    && self.max.is_none_or(|max| number <= max)
                    && self.step.is_none_or(|step| {
                        let steps = (number - self.min.unwrap_or(0.0)) / step;
                        (steps - steps.round()).abs() <= 1e-8
                    })
            }),
            SettingKind::Select => value.as_str().is_some_and(|value| {
                self.options
                    .iter()
                    .flatten()
                    .any(|option| option.value == value)
            }),
            SettingKind::Runner | SettingKind::Workspace | SettingKind::Bot => {
                value.as_str().is_some_and(|value| !value.trim().is_empty())
            }
            SettingKind::Text | SettingKind::Textarea => value
                .as_str()
                .is_some_and(|value| !self.required || !value.trim().is_empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginDiscoveryIssue {
    Unavailable {
        path: PathBuf,
        message: String,
    },
    Duplicate {
        id: String,
        kept: PathBuf,
        ignored: PathBuf,
    },
}

#[derive(Debug, Error)]
pub(crate) enum ManifestError {
    #[error("无法读取清单（{0}）")]
    Io(#[from] io::Error),
    #[error("清单 TOML 无效（{0}）")]
    Toml(String),
    #[error("{0}")]
    Invalid(&'static str),
}

pub(crate) fn read_manifest(
    path: &Path,
) -> Result<(PluginManifest, Option<Vec<String>>), ManifestError> {
    let manifest: PluginManifest = toml::from_str(&fs::read_to_string(path)?).map_err(|error| {
        let message = error.message();
        if message.contains("`permissions`") {
            ManifestError::Invalid("v3 协议已全面放开能力，不再使用 permissions 字段，请将其移除")
        } else {
            ManifestError::Toml(message.into())
        }
    })?;
    if manifest.protocol_version != PROTOCOL_VERSION {
        return Err(ManifestError::Invalid(
            "插件协议不兼容：当前宿主仅支持 protocol_version = 3",
        ));
    }
    if !valid_id(&manifest.id) {
        return Err(ManifestError::Invalid(
            "id 需要由字母、数字、连字符或下划线组成",
        ));
    }
    if manifest.name.trim().is_empty() || manifest.version.trim().is_empty() {
        return Err(ManifestError::Invalid("name 和 version 不能为空"));
    }

    let slots: BTreeSet<_> = manifest.slots.iter().collect();
    if slots.len() != manifest.slots.len() {
        return Err(ManifestError::Invalid("slots 不能重复"));
    }
    if let Some(width) = manifest.right_panel_width {
        if !slots.contains(&PluginSlot::RightPanel) || !(280..=720).contains(&width) {
            return Err(ManifestError::Invalid(
                "right_panel_width 需要声明 right_panel 槽位，且宽度必须在 280 到 720 之间",
            ));
        }
    }
    if (slots.contains(&PluginSlot::MainHeader) || slots.contains(&PluginSlot::HeaderTools))
        && (!slots.contains(&PluginSlot::MainView)
            || !manifest
                .entries
                .rail
                .as_ref()
                .is_some_and(|rail| rail.target == RailTarget::MainView))
    {
        return Err(ManifestError::Invalid(
            "main_header / header_tools 需要 main_view 槽位和指向 main_view 的 entries.rail",
        ));
    }

    if let Some(rail) = &manifest.entries.rail {
        if rail.icon.trim().is_empty() || rail.label.trim().is_empty() {
            return Err(ManifestError::Invalid(
                "entries.rail 的 icon 和 label 不能为空",
            ));
        }
        match rail.target {
            RailTarget::MainView if !slots.contains(&PluginSlot::MainView) => {
                return Err(ManifestError::Invalid(
                    "entries.rail.target = \"main_view\" 需要同时声明 main_view 槽位",
                ));
            }
            RailTarget::RightPanel if !slots.contains(&PluginSlot::RightPanel) => {
                return Err(ManifestError::Invalid(
                    "entries.rail.target = \"right_panel\" 需要同时声明 right_panel 槽位",
                ));
            }
            _ => {}
        }
        if rail.sidebar_mode == Some(SidebarMode::Plugin)
            && !slots.contains(&PluginSlot::LeftSidebar)
        {
            return Err(ManifestError::Invalid(
                "sidebar_mode = \"plugin\" 需要同时声明 left_sidebar 槽位",
            ));
        }
        if rail.target == RailTarget::RightPanel && rail.main_layout.is_some() {
            return Err(ManifestError::Invalid(
                "entries.rail.main_layout 仅适用于 target = \"main_view\"",
            ));
        }
        if rail.target == RailTarget::RightPanel && rail.hide_host_header.is_some() {
            return Err(ManifestError::Invalid(
                "entries.rail.hide_host_header 仅适用于 target = \"main_view\"",
            ));
        }
    } else if slots.contains(&PluginSlot::MainView) || slots.contains(&PluginSlot::LeftSidebar) {
        return Err(ManifestError::Invalid(
            "声明 main_view 或 left_sidebar 槽位需要配置 entries.rail",
        ));
    }

    if let Some(webview) = &manifest.webview {
        let mut owned = BTreeSet::new();
        for slot in webview.effective_slots() {
            if !matches!(
                slot,
                PluginSlot::MainView | PluginSlot::CommandTab | PluginSlot::RightPanel
            ) || !slots.contains(slot)
                || !owned.insert(slot)
            {
                return Err(ManifestError::Invalid(
                    "webview.slots 只能包含已声明且不重复的 main_view、command_tab、right_panel",
                ));
            }
        }
        if owned.contains(&PluginSlot::MainView)
            && !manifest
                .entries
                .rail
                .as_ref()
                .is_some_and(|rail| rail.target == RailTarget::MainView)
        {
            return Err(ManifestError::Invalid(
                "webview 需要 main_view 槽位和指向 main_view 的 entries.rail",
            ));
        }
        let entry = Path::new(&webview.entry);
        if entry.is_absolute()
            || webview.entry.contains(['\0', '\\'])
            || matches!(webview.entry.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
            || entry.components().any(|part| part == Component::ParentDir)
            || !entry
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm")
                })
        {
            return Err(ManifestError::Invalid(
                "webview.entry 需要插件目录内的 .html 或 .htm 相对路径",
            ));
        }
        let plugin_dir = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .canonicalize()?;
        let entry = plugin_dir.join(entry).canonicalize()?;
        if !entry.starts_with(&plugin_dir) || entry == plugin_dir || !entry.is_file() {
            return Err(ManifestError::Invalid(
                "webview.entry 必须指向插件目录内的常规文件",
            ));
        }
    }

    let mut runner_ids = BTreeSet::new();
    for runner in &manifest.runners {
        if !valid_id(&runner.id)
            || !runner_ids.insert(&runner.id)
            || runner
                .display_name
                .as_deref()
                .is_some_and(|name| name.trim().is_empty())
            || runner.models.iter().any(|model| model.trim().is_empty())
            || runner.models.iter().collect::<BTreeSet<_>>().len() != runner.models.len()
            || runner.commands.iter().any(|command| {
                !RunnerSlashCommand::valid_name(&command.name) || command.source.trim().is_empty()
            })
            || runner
                .commands
                .iter()
                .map(|command| &command.name)
                .collect::<BTreeSet<_>>()
                .len()
                != runner.commands.len()
            || runner
                .default_model
                .as_ref()
                .is_some_and(|model| !runner.models.is_empty() && !runner.models.contains(model))
        {
            return Err(ManifestError::Invalid(
                "执行器需要唯一合法的 id，默认模型须来自无重复的模型列表，指令名称须合法且唯一",
            ));
        }
    }

    let mut bot_ids = BTreeSet::new();
    for bot in &manifest.bots {
        if !valid_id(&bot.id) || !bot_ids.insert(&bot.id) || bot.display_name.trim().is_empty() {
            return Err(ManifestError::Invalid(
                "Bot 声明需要唯一合法的 id 和非空 display_name",
            ));
        }
    }

    if let Some(mcp) = &manifest.mcp {
        if mcp.targets.is_empty()
            || mcp.targets.iter().collect::<BTreeSet<_>>().len() != mcp.targets.len()
        {
            return Err(ManifestError::Invalid("mcp.targets 不能为空且不能重复"));
        }
    }

    let actions = &manifest.entries.header_actions;
    let mut action_ids = BTreeSet::new();
    if actions.len() > 2
        || actions.iter().any(|action| {
            !valid_id(&action.id)
                || !action_ids.insert(&action.id)
                || action.icon.trim().is_empty()
                || action.label.trim().is_empty()
        })
    {
        return Err(ManifestError::Invalid(
            "header_actions 最多 2 项，id 必须合法且唯一，icon 和 label 不能为空",
        ));
    }
    for action in actions {
        if action.scope == Some(ActionScope::ViewLocal) && !slots.contains(&PluginSlot::MainView) {
            return Err(ManifestError::Invalid("view_local 需要 main_view"));
        }
        if action
            .surfaces
            .iter()
            .flatten()
            .any(|mode| !slots.contains(&action.surface_slot(*mode)))
        {
            return Err(ManifestError::Invalid("surfaces 缺少对应槽位"));
        }
    }
    if actions.iter().any(|action| {
        action.mode == HeaderActionMode::Popover
            || action
                .surfaces
                .as_ref()
                .is_some_and(|m| m.contains(&SurfaceMode::Card))
    }) != manifest.slots.contains(&PluginSlot::Popover)
    {
        return Err(ManifestError::Invalid(
            r#"popover 槽位和浮卡入口必须同时声明"#,
        ));
    }

    for menu in [&manifest.menus.session, &manifest.menus.message] {
        if menu.len() > 8
            || menu.iter().any(|item| {
                !valid_id(&item.id) || item.label.trim().is_empty() || !action_ids.insert(&item.id)
            })
        {
            return Err(ManifestError::Invalid(
                "菜单项最多 8 项，id 必须合法且在插件内唯一，label 不能为空",
            ));
        }
    }

    if manifest
        .rich_blocks
        .iter()
        .any(|lang| lang.trim().is_empty())
    {
        return Err(ManifestError::Invalid("rich_blocks 语言标识不能为空"));
    }

    let mut handler_ids = BTreeSet::new();
    let mut has_fallback = false;
    for handler in &manifest.file_handlers {
        let mut extensions = BTreeSet::new();
        if !valid_id(&handler.id)
            || !handler_ids.insert(&handler.id)
            || handler.label.trim().is_empty()
            || handler.extensions.is_empty()
            || handler.extensions.iter().any(|extension| {
                if extension == "*" {
                    return std::mem::replace(&mut has_fallback, true);
                }
                !extension.split('.').all(valid_id)
                    || !extensions.insert(extension.to_ascii_lowercase())
            })
        {
            return Err(ManifestError::Invalid(
                "file_handlers 需要唯一合法的 id、非空 label 和不重复的文件扩展名",
            ));
        }
    }

    let mut keys = BTreeSet::new();
    if manifest.settings.len() > 32
        || manifest.settings.iter().any(|field| {
            !valid_id(&field.key) || !keys.insert(&field.key) || field.label.trim().is_empty()
        })
    {
        return Err(ManifestError::Invalid(
            "settings 最多 32 项，key 必须合法且唯一，label 不能为空",
        ));
    }
    for field in &manifest.settings {
        if field.secret && field.kind != SettingKind::Text {
            return Err(ManifestError::Invalid("secret 仅可用于 text 设置"));
        }
        if let Some(value) = &field.default {
            if field.secret
                || matches!(
                    field.kind,
                    SettingKind::Runner | SettingKind::Workspace | SettingKind::Bot
                )
                || !field.accepts(value)
            {
                return Err(ManifestError::Invalid(
                    "设置的 default 与字段类型、范围或密钥要求不符",
                ));
            }
        }
        let numbers = [field.min, field.max, field.step];
        if numbers
            .iter()
            .flatten()
            .any(|number| !number.is_finite() || field.kind != SettingKind::Number)
            || field.min.zip(field.max).is_some_and(|(min, max)| min > max)
            || field.step.is_some_and(|step| step <= 0.0)
        {
            return Err(ManifestError::Invalid(
                "min、max、step 仅可用于 number 设置，且要求 min ≤ max、step > 0",
            ));
        }
        let mut values = BTreeSet::new();
        match &field.options {
            Some(options)
                if field.kind == SettingKind::Select
                    && !options.is_empty()
                    && options.len() <= 64
                    && options.iter().all(|option| {
                        !option.value.trim().is_empty()
                            && !option.label.trim().is_empty()
                            && values.insert(&option.value)
                    }) => {}
            None if field.kind != SettingKind::Select => {}
            _ => {
                return Err(ManifestError::Invalid(
                    "options 仅用于 select 设置，需要 1 至 64 个有效且唯一的选项",
                ))
            }
        }
        if field.kind == SettingKind::Boolean && field.placeholder.is_some() {
            return Err(ManifestError::Invalid("boolean 设置不支持 placeholder"));
        }
    }

    if manifest.entries.session_notifications
        && (manifest.entry.is_none() || manifest.activation != ActivationMode::Startup)
    {
        return Err(ManifestError::Invalid(
            "entries.session_notifications 需要声明 entry 并使用 startup 激活模式",
        ));
    }
    if manifest.remote_surface && manifest.entry.is_none() {
        return Err(ManifestError::Invalid("remote_surface 需要声明 entry"));
    }
    let argv = match &manifest.entry {
        Some(entry) => {
            let args = shlex::split(entry)
                .filter(|args| {
                    args.first()
                        .is_some_and(|program| !program.trim().is_empty())
                })
                .filter(|args| args.iter().all(|arg| !arg.contains('\0')))
                .ok_or(ManifestError::Invalid("entry 需要有效的启动命令及参数"))?;
            Some(args)
        }
        None => {
            if manifest.bots.iter().any(|bot| bot.managed)
                || !manifest.runners.is_empty()
                || !manifest.file_handlers.is_empty()
                || manifest.mcp.is_some()
            {
                return Err(ManifestError::Invalid(
                    "执行器、文件处理器、MCP 和托管 Bot 需要声明 entry",
                ));
            }
            if manifest.webview.is_some() {
                if manifest.slots != [PluginSlot::MainView]
                    || !manifest.rich_blocks.is_empty()
                    || !manifest.menus.session.is_empty()
                    || !manifest.menus.message.is_empty()
                    || !manifest.entries.header_actions.is_empty()
                    || manifest.entries.composer_footer
                    || manifest.entries.session_tags
                    || manifest.entries.turn_annotations
                {
                    return Err(ManifestError::Invalid(
                        "纯前端 WebView 插件仅支持 main_view 槽位，菜单、富内容和微位需要声明 entry",
                    ));
                }
            } else if manifest.bots.is_empty() || !manifest.slots.is_empty() {
                return Err(ManifestError::Invalid(
                    "省略 entry 仅适用于纯声明网页 Bot 或纯前端 WebView 插件",
                ));
            }
            None
        }
    };

    if manifest.activation == ActivationMode::OnDemand
        && (!manifest.runners.is_empty()
            || manifest.mcp.is_some()
            || manifest.entries.composer_footer
            || manifest.entries.session_tags
            || manifest.entries.turn_annotations
            || manifest.bots.iter().any(|bot| bot.managed))
    {
        return Err(ManifestError::Invalid(
            "声明执行器、MCP、托管 Bot 或常驻微位的插件必须使用 startup 激活模式",
        ));
    }

    Ok((manifest, argv))
}

pub(crate) fn default_roots(home: Option<&Path>, cwd: &Path, exe: Option<&Path>) -> Vec<PathBuf> {
    let bundle_plugins = exe
        .and_then(Path::parent)
        .filter(|dir| dir.ends_with("Contents/MacOS"))
        .and_then(Path::parent)
        .map(|contents| contents.join("Resources/plugins"))
        .filter(|root| root.is_dir());
    home.into_iter()
        .map(|home| home.join(".config/tether/plugins"))
        .chain([cwd.join("plugins")])
        .chain(bundle_plugins)
        .collect()
}

pub(crate) fn scan(
    roots: impl IntoIterator<Item = impl AsRef<Path>>,
) -> (
    BTreeMap<String, (PathBuf, PluginManifest)>,
    Vec<PluginDiscoveryIssue>,
) {
    let mut plugins = BTreeMap::<String, (PathBuf, PluginManifest)>::new();
    let mut issues = Vec::new();
    for root in roots {
        let root = root.as_ref();
        let entries = match std::path::absolute(root).and_then(fs::read_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                issues.push(PluginDiscoveryIssue::Unavailable {
                    path: root.into(),
                    message: error.to_string(),
                });
                continue;
            }
        };
        let mut paths = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) if entry.path().is_dir() => paths.push(entry.path().join("plugin.toml")),
                Ok(_) => {}
                Err(error) => issues.push(PluginDiscoveryIssue::Unavailable {
                    path: root.into(),
                    message: error.to_string(),
                }),
            }
        }
        paths.sort_unstable();
        for path in paths {
            match read_manifest(&path) {
                Ok((manifest, _)) => match plugins.entry(manifest.id.clone()) {
                    Entry::Vacant(entry) => {
                        entry.insert((path, manifest));
                    }
                    Entry::Occupied(entry) => issues.push(PluginDiscoveryIssue::Duplicate {
                        id: manifest.id,
                        kept: entry.get().0.clone(),
                        ignored: path,
                    }),
                },
                Err(ManifestError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => issues.push(PluginDiscoveryIssue::Unavailable {
                    path,
                    message: error.to_string(),
                }),
            }
        }
    }
    (plugins, issues)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"
protocol_version = 3
id = "demo"
name = "示例插件"
version = "0.1.0"
entry = 'python3 "main script.py"'
slots = ["settings_section", "right_panel", "left_sidebar", "main_view"]

[entries.rail]
icon = "blocks"
label = "示例"
target = "main_view"
sidebar_mode = "plugin"
"#;

    #[test]
    fn right_panel_width_requires_slot_and_inclusive_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugin.toml");
        for width in [279, 280, 720, 721] {
            let source = format!("right_panel_width = {width}\n{MANIFEST}");
            fs::write(&path, &source).unwrap();
            assert_eq!(read_manifest(&path).is_ok(), (280..=720).contains(&width));
            fs::write(&path, source.replace("\"right_panel\", ", "")).unwrap();
            assert!(read_manifest(&path).is_err());
        }
    }

    #[test]
    fn validates_v3_manifest_without_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugin.toml");
        fs::write(&path, MANIFEST).unwrap();
        let (manifest, argv) = read_manifest(&path).unwrap();
        assert_eq!(manifest.id, "demo");
        assert_eq!(argv.unwrap(), ["python3", "main script.py"]);
        assert_eq!(
            manifest
                .entries
                .rail
                .as_ref()
                .unwrap()
                .effective_sidebar_mode(true),
            SidebarMode::Plugin
        );
        assert_eq!(
            manifest.entries.rail.unwrap().effective_main_layout(),
            MainLayout::Scroll
        );

        for (old, new) in [
            ("protocol_version = 3", "protocol_version = 2"),
            (
                "protocol_version = 3",
                "protocol_version = 3\npermissions = []",
            ),
            ("id = \"demo\"", "id = '../demo'"),
            ("entry = 'python3 \"main script.py\"'", "entry = ' '"),
            (
                "target = \"main_view\"",
                "target = \"right_panel\"\nmain_layout = \"fixed\"",
            ),
            (
                "target = \"main_view\"",
                "target = \"right_panel\"\nhide_host_header = false",
            ),
        ] {
            fs::write(&path, MANIFEST.replace(old, new)).unwrap();
            assert!(read_manifest(&path).is_err(), "应拦截 {new:?}");
        }
    }
}
