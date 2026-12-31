mod avatar;
#[cfg(any(target_os = "macos", test))]
mod bot_web;
mod bridge;
mod chat;
mod diff_editor;
mod markdown;
mod model_picker;
mod motion;
mod new_session;
pub(crate) mod palette;
mod plugin;
mod reading_position;
mod session;
mod settings;
mod sidebar_collapse;
mod slash_composer;
mod tab_strip;
mod toast;
mod workspace;

#[cfg(test)]
mod tests;

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    env, io,
    rc::Rc,
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

use gpui_kit::{
    base::{
        async_util::{unbounded, Receiver},
        h_flex, v_flex, Placement,
    },
    component::{
        button::{Button, ButtonVariants},
        input::{InputEvent, InputState, TextareaState},
        label::Label,
        menu::{DropdownMenu, PopupMenu},
        tooltip::Tooltip,
        ActiveTheme, Icon,
    },
    prelude::FluentBuilder as _,
    *,
};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSString, NSUserDefaults};
use tether_core::{
    FollowUpMode, PermissionMode, RuntimeError, RuntimeEvent, SessionEventKind, SqliteStore,
    TetherRuntime,
};
use tether_plugins::{PluginHost, RailTarget, RightPanelMode, SessionNotificationEvent};

use crate::{
    icons::AppIcon,
    notifications::{
        format_approval_notification, format_question_notification, format_session_notification,
        should_notify_session, NotificationAction, NotificationManager,
    },
    permissions::SystemPermissions,
    plugin_worker::PluginWorker,
    state::ConsoleState,
};

use self::{
    bridge::BridgeState,
    chat::timeline::ChatViewport,
    model_picker::{OpenModelPicker, PickerState},
    motion::quiet_button,
    new_session::{DraftOptions, SessionDraft},
    palette::{tabular_numbers, Palette, RADIUS_CARD, RADIUS_CONTROL, RADIUS_MICRO},
    plugin::{plugin_icon, OverlayTrigger, PluginsState},
    reading_position::{ReadingAnchor, SessionReadingAnchors},
    session::{
        minimap::TurnMinimap, question::SessionQuestionDraft, SessionSortMode,
        WorkspaceSessionOrder,
    },
    settings::SettingsSection,
    toast::{Toast, ToastKind},
    workspace::{SidebarDragKind, WorkspaceGroupEdit},
};

const READING_WIDTH: f32 = 720.;
pub(crate) const TOP_INSET: f32 = 0.;
pub(crate) const CHROME_TOP: f32 = 42.;
const GAP: f32 = 9.;
const ISLAND_TOP: f32 = TOP_INSET + CHROME_TOP + GAP;
const MAIN_HEADER_BOTTOM: f32 = ISLAND_TOP + 1. + CHROME_TOP;
// 导航栏和侧栏的布局占位包含各自的右侧拖动缝隙。
const RAIL_ISLAND_WIDTH: f32 = 56.;
const RAIL_WIDTH: f32 = RAIL_ISLAND_WIDTH + 2. * GAP;
const SIDEBAR_WIDTH: f32 = 236. + GAP;
const PLUGIN_PANEL_WIDTH: f32 = 280.;
// 主岛两侧各有 1px 描边，停靠后正文仍需保留 640px。
const MIN_MAIN_WIDTH: f32 = 640. + 2.;

#[derive(Debug, Clone, PartialEq)]
enum Edge {
    Sidebar,
    Card {
        plugin: String,
        entry: String,
        limit: f32,
        tab: Option<String>,
    },
    Panel {
        docked: bool,
        plugin: String,
        tab: Option<String>,
        limit: f32,
    },
    Morph {
        plugin: String,
        entry: String,
        from: tether_plugins::SurfaceMode,
        to: tether_plugins::SurfaceMode,
    },
}

// 仅 ui.set_surface 升格时存在，普通全尺寸弹窗没有入口或回退形态。
struct PromotedModal {
    entry: String,
    view: View,
    from: Option<tether_plugins::SurfaceMode>,
    inspector: bool,
    scan: u64,
}

struct ShellDrag {
    edge: Edge,
    start: Point<Pixels>,
    initial: f32,
    delta: f32,
    double_click: bool,
}

impl ShellDrag {
    fn raw(&self, position: Point<Pixels>) -> f32 {
        match self.edge {
            Edge::Sidebar => (position.x - self.start.x).into(),
            Edge::Card { .. } | Edge::Panel { .. } => (self.start.x - position.x).into(),
            Edge::Morph {
                from: tether_plugins::SurfaceMode::Card,
                ..
            } => (position.y - self.start.y).into(),
            Edge::Morph { .. } => (self.start.y - position.y).into(),
        }
    }

    fn update(&mut self, position: Point<Pixels>) {
        self.delta = self.raw(position);
        // 与 GPUI 的拖动起始距离一致。连击的第二次按下仍可开始一次正常拖动。
        if self.double_click && (position - self.start).magnitude() > 2. {
            self.double_click = false;
        }
    }

    fn armed(&self) -> bool {
        match self.edge {
            Edge::Sidebar => self.initial + self.delta <= 200. - 52.,
            Edge::Card { limit, ref tab, .. } | Edge::Panel { limit, ref tab, .. } => {
                tab.is_some() && self.initial + self.delta >= limit.max(self.initial) + 64.
            }
            Edge::Morph { .. } => self.delta >= 56.,
        }
    }

    fn visual(&self) -> f32 {
        // 阈值处的斜率保持为 1，越界越远阻力越大，额外行程不超过 32px。
        let rubber = |d: f32| 32. * d / (d + 32.);
        let width = self.initial + self.delta;
        match self.edge {
            Edge::Sidebar if width < 200. => 200. - 28. * (200. - width) / (260. - width),
            Edge::Sidebar => width.min(400.),
            Edge::Card { limit, ref tab, .. } | Edge::Panel { limit, ref tab, .. } => {
                // 从标签页回缩途中接管时，实绘宽度可能仍大于普通上限。
                let start_limit = limit.max(self.initial);
                if width > start_limit && tab.is_some() {
                    start_limit + rubber(width - start_limit)
                } else {
                    width.clamp(260_f32.min(self.initial), start_limit)
                }
            }
            Edge::Morph { .. } => self.delta.clamp(0., 56.) + rubber((self.delta - 56.).max(0.)),
        }
    }
}

fn raised<T: Styled>(el: T, p: Palette, radius: f32, level: palette::Elevation) -> T {
    el.relative()
        .rounded(px(radius))
        .border_1()
        .border_color(p.island_border)
        .shadow(level.shadows(p.is_dark))
}

fn browser_header(p: Palette) -> Div {
    h_flex()
        .h(px(CHROME_TOP))
        .w_full()
        .flex_shrink_0()
        .min_w_0()
        .px_2()
        .rounded_t(px(19.))
        .bg(p.island_bg)
}

pub(crate) fn bind_diff_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-s", diff_editor::SaveDiff, Some("EditableDiff")),
        KeyBinding::new("alt-down", diff_editor::NextHunk, Some("DiffView")),
        KeyBinding::new("alt-up", diff_editor::PrevHunk, Some("DiffView")),
    ]);
}
const DEFAULT_RAIL_ORDER: [BuiltInRailView; 3] = [
    BuiltInRailView::Command,
    BuiltInRailView::BotWeb,
    BuiltInRailView::Plugins,
];
#[cfg(target_os = "macos")]
const RAIL_ORDER_KEY: &str = "LeftRailOrder";
#[cfg(target_os = "macos")]
const SESSION_SORT_MODE_KEY: &str = "SessionSortMode";
#[cfg(target_os = "macos")]
const WORKSPACE_SESSION_ORDER_KEY: &str = "WorkspaceSessionOrder";
#[cfg(target_os = "macos")]
const FOLLOW_UP_MODE_KEY: &str = "FollowUpMode";
#[cfg(target_os = "macos")]
const PERMISSION_MODE_KEY: &str = "PermissionMode";
const MOTION_MODE_KEY: &str = "MotionMode";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BuiltInRailView {
    Command,
    BotWeb,
    Plugins,
    Settings,
}

impl BuiltInRailView {
    fn key(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::BotWeb => "bot_web",
            Self::Plugins => "plugins",
            Self::Settings => "settings",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Self::Command => AppIcon::MessageSquareCode,
            Self::BotWeb => AppIcon::Bot,
            Self::Plugins => AppIcon::Blocks,
            Self::Settings => AppIcon::Settings,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Command => "指挥台",
            Self::BotWeb => "Bot 网页",
            Self::Plugins => "插件",
            Self::Settings => "设置",
        }
    }
    fn view(self) -> View {
        match self {
            Self::Command => View::Command,
            Self::BotWeb => View::BotWeb,
            Self::Plugins => View::Plugins,
            Self::Settings => View::Settings,
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
enum View {
    Command,
    BotWeb,
    Plugins,
    Settings,
    Plugin(String),
}
impl View {
    fn key(&self) -> &str {
        match self {
            Self::Plugin(id) => id,
            Self::Command => "command",
            Self::BotWeb => "bot_web",
            Self::Plugins => "plugins",
            Self::Settings => "settings",
        }
    }

    fn initial(value: Option<&str>, open_bot_web: bool) -> Self {
        match value {
            Some("command") => Self::Command,
            Some("bot_web" | "bot-web" | "web" | "brain_web" | "brain-web") => Self::BotWeb,
            Some("plugins") => Self::Plugins,
            Some("bridge" | "settings") => Self::Settings,
            _ if open_bot_web => Self::BotWeb,
            _ => Self::Command,
        }
    }

    fn title(&self) -> &'static str {
        match self {
            Self::Plugin(_) => "插件",
            Self::Command => "指挥台",
            Self::BotWeb => "Bot 网页",
            Self::Plugins => "插件",
            Self::Settings => "设置",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RailItem {
    BuiltIn(BuiltInRailView),
    Plugin(String),
}

fn merge_rail_order<'a>(
    saved: &[RailItem],
    visible_plugins: impl Iterator<Item = &'a str>,
) -> Vec<RailItem> {
    let mut order = saved.to_vec();
    for id in visible_plugins {
        let item = RailItem::Plugin(id.to_owned());
        if !order.contains(&item) {
            order.push(item);
        }
    }
    order
}

fn reorder_rail(order: &mut [RailItem], dragged: &RailItem, target: &RailItem) -> bool {
    let Some(source_slot) = order.iter().position(|item| item == dragged) else {
        return false;
    };
    let Some(target_slot) = order.iter().position(|item| item == target) else {
        return false;
    };
    if source_slot == target_slot {
        return false;
    }
    if source_slot < target_slot {
        order[source_slot..=target_slot].rotate_left(1);
    } else {
        order[target_slot..=source_slot].rotate_right(1);
    }
    true
}

#[cfg(any(target_os = "macos", test))]
fn serialize_rail_order(order: &[RailItem]) -> String {
    order
        .iter()
        .map(|item| match item {
            RailItem::BuiltIn(view) => view.key().to_owned(),
            RailItem::Plugin(id) => format!("plugin:{id}"),
        })
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(any(target_os = "macos", test))]
fn parse_rail_order(raw: &str) -> Vec<RailItem> {
    let built_ins = DEFAULT_RAIL_ORDER.map(RailItem::BuiltIn);
    let mut order = Vec::new();
    for key in raw.split(',').map(str::trim) {
        let key = if key == "brain_web" { "bot_web" } else { key };
        let item = if let Some(id) = key.strip_prefix("plugin:") {
            // 和清单的插件 ID 格式一致，允许暂时未出现在目录中的插件。
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                continue;
            }
            RailItem::Plugin(id.to_owned())
        } else if let Some(view) = DEFAULT_RAIL_ORDER
            .into_iter()
            .find(|view| view.key() == key)
        {
            RailItem::BuiltIn(view)
        } else {
            continue;
        };
        if !order.contains(&item) {
            order.push(item);
        }
    }
    for item in built_ins {
        if !order.contains(&item) {
            order.push(item);
        }
    }
    order
}

pub(crate) struct TetherWindow {
    #[cfg(test)]
    render_count: usize,
    #[cfg(target_os = "macos")]
    embed_webviews: std::rc::Rc<std::cell::RefCell<crate::embed_webview::EmbedWebViewHost>>,
    #[cfg(target_os = "macos")]
    quick_look: Option<crate::quick_look::QuickLook>,
    #[cfg(target_os = "macos")]
    plugin_webview: std::rc::Rc<std::cell::RefCell<crate::plugin_webview::PluginWebViewHost>>,
    runtime: Option<Arc<TetherRuntime>>,
    _runtime_events: Option<Task<()>>,
    startup_error: Option<SharedString>,
    state: ConsoleState,
    bridge: BridgeState,
    view: View,
    rail_order: Vec<RailItem>,
    rail_scroll: ScrollHandle,
    draft_return_session: Option<String>,
    session_draft: Option<SessionDraft>,
    parked_drafts: HashMap<String, SessionDraft>,
    last_draft_options: Option<DraftOptions>,
    composer_picker: PickerState,
    title_picker: PickerState,
    generating_titles: HashSet<String>,
    model_picker: Option<OpenModelPicker>,
    workspace_path: Entity<InputState>,
    show_workspace_path: bool,
    workspace_group_name: Entity<InputState>,
    workspace_group_edit: Option<WorkspaceGroupEdit>,
    active_sidebar_drag: Option<SidebarDragKind>,
    collapsed_workspaces: HashSet<String>,
    collapsed_workspace_groups: HashSet<String>,
    sidebar_collapse_preferences: sidebar_collapse::Preferences,
    workspace_session_limits: HashMap<String, usize>,
    sidebar_scroll: ScrollHandle,
    locate_scroll_target: Option<String>,
    located_session: Option<String>,
    locate_generation: usize,
    locate_timer: Option<Task<()>>,
    show_sessions_in_sidebar: bool,
    sidebar_width: f32,
    shell_drag: Option<ShellDrag>,
    promoted_modal: Option<PromotedModal>,
    surface_morph: motion::SurfaceMorph,
    web_drag_handles: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    collapsed_sidebars: HashSet<View>,
    session_sort_mode: SessionSortMode,
    sidebar_order: session::SidebarOrder,
    follow_up_mode: FollowUpMode,
    permission_mode: PermissionMode,
    system_permissions: Option<SystemPermissions>,
    checking_permissions: bool,
    accent_picker: settings::AccentPicker,
    updater: crate::updater::Updater,
    update_events: Option<tokio::sync::mpsc::UnboundedSender<serde_json::Value>>,
    update_source: Entity<InputState>,
    update_source_open: bool,
    settings_section: SettingsSection,
    attachment_status: settings::AttachmentStatus,
    settings_scroll: ScrollHandle,
    settings_plugin_target: Option<String>,
    workspace_session_order: WorkspaceSessionOrder,
    open_overlays: HashSet<SharedString>,
    open_session_menu: Option<String>,
    open_workspace_menu: Option<String>,
    open_workspace_group_menu: Option<String>,
    session_turn_limits: HashMap<String, usize>,
    drafts: HashMap<String, Entity<TextareaState>>,
    slash_composer: slash_composer::SlashComposer,
    draft_images: HashMap<String, Vec<crate::attachments::DraftImage>>,
    submitting_images: HashSet<String>,
    pending_removals: HashSet<workspace::Removal>,
    question_drafts: HashMap<String, SessionQuestionDraft>,
    expanded_events: HashMap<String, String>,
    inline_diffs: RefCell<chat::blocks::DiffCache>,
    turn_minimap: RefCell<TurnMinimap>,
    thumbnails: Rc<RefCell<crate::attachments::ThumbnailCache>>,
    session_viewports: HashMap<String, ChatViewport>,
    recent_session_views: Vec<String>,
    session_reading_anchors: SessionReadingAnchors,
    reading_anchor_write: Option<Task<()>>,
    timeline_focus: FocusHandle,
    _window_keystrokes: Subscription,
    plugin_panel_open: bool,
    web_sessions_collapsed: bool,
    notifications: NotificationManager,
    unread_bot_webs: HashSet<String>,
    #[cfg(any(target_os = "macos", test))]
    bot_web: bot_web::BotWebState,
    plugins: PluginsState,
    toast: Option<Toast>,
    toast_timer: Option<Task<()>>,
}

impl TetherWindow {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        notifications: NotificationManager,
        notification_actions: Receiver<NotificationAction>,
    ) -> Self {
        if cx
            .background_executor()
            .scheduler_executor()
            .scheduler()
            .as_test()
            .is_none()
        {
            let reduced = palette::read_pref(MOTION_MODE_KEY, cx).as_deref() == Some("crisp");
            motion::apply_preference(reduced, cx);
        }
        let mut view = Self::loading(
            window,
            cx,
            View::initial(
                env::var("TETHER_INITIAL_VIEW").ok().as_deref(),
                env::var("TETHER_OPEN_BOT_WEB")
                    .or_else(|_| env::var("TETHER_OPEN_BRAIN_WEB"))
                    .as_deref()
                    == Ok("1"),
            ),
            plugin::initial_panel_open(env::var("TETHER_OPEN_PLUGINS").ok().as_deref()),
        );
        #[cfg(target_os = "macos")]
        {
            let defaults = NSUserDefaults::standardUserDefaults();
            if let Some(order) = defaults.stringForKey(&NSString::from_str(RAIL_ORDER_KEY)) {
                view.rail_order = parse_rail_order(&order.to_string());
            }
            if let Some(mode) = defaults.stringForKey(&NSString::from_str(SESSION_SORT_MODE_KEY)) {
                view.session_sort_mode = SessionSortMode::parse(&mode.to_string());
            }
            if let Some(mode) = defaults.stringForKey(&NSString::from_str(FOLLOW_UP_MODE_KEY)) {
                view.follow_up_mode = settings::parse_follow_up_mode(&mode.to_string());
            }
            if let Some(mode) = defaults.stringForKey(&NSString::from_str(PERMISSION_MODE_KEY)) {
                view.permission_mode = settings::parse_permission_mode(&mode.to_string());
            }
            if let Some(order) =
                defaults.stringForKey(&NSString::from_str(WORKSPACE_SESSION_ORDER_KEY))
            {
                view.workspace_session_order =
                    session::parse_workspace_session_order(&order.to_string());
            }
        }
        (view.collapsed_workspaces, view.collapsed_workspace_groups) =
            view.sidebar_collapse_preferences.load();
        view.session_reading_anchors = reading_position::load();
        cx.on_app_quit(|view, _| {
            if view.reading_anchor_write.take().is_some() {
                reading_position::save(&view.session_reading_anchors);
            }
            async {}
        })
        .detach();
        view.notifications = notifications;
        view.notifications.ensure_delegate();
        view.notifications.request_authorization_if_enabled();
        #[cfg(target_os = "macos")]
        view.subscribe_web_notifications(window, cx);

        if view.view == View::Settings {
            view.refresh_system_permissions(cx);
        }
        let (events, updates) = tokio::sync::mpsc::unbounded_channel();
        view.update_events = Some(events);
        if !cfg!(test) {
            let timer = cx.background_executor().timer(Duration::from_secs(5));
            cx.spawn(async move |view, cx| {
                timer.await;
                let _ = view.update(cx, |view, cx| {
                    #[cfg(target_os = "macos")]
                    view.updater.cleanup_backup();
                    if view.updater.auto_check()
                        && view.updater.source().is_some()
                        && view.updater.phase == crate::updater::Phase::Idle
                    {
                        view.start_update(false, cx);
                    }
                });
            })
            .detach();
        }
        let permission_mode = view.permission_mode;
        let load = cx.background_spawn(async move {
            let store = match env::var_os("TETHER_DB_PATH").filter(|path| !path.is_empty()) {
                Some(path) => SqliteStore::open(path),
                None => SqliteStore::open_default(),
            }?;
            let runtime = Arc::new(TetherRuntime::with_default_runners(store)?);
            runtime.set_permission_mode(permission_mode);
            let subscription = runtime.subscribe();
            let state = ConsoleState::load(&runtime)?;
            let bridge = BridgeState::open(runtime.clone());
            let plugins = PluginWorker::start(
                runtime.clone(),
                bridge.as_ref().ok().map(|startup| startup.manager()),
                move |runtime, bridge| {
                    let host = PluginHost::discover_with_bridge(runtime, bridge)?;
                    host.forward_update_events(updates);
                    Ok(host)
                },
            );
            Ok::<_, RuntimeError>((runtime, subscription, state, bridge, plugins))
        });
        cx.spawn_in(window, async move |view, cx| {
            let loaded = load.await;
            let _ = view.update_in(cx, |view, window, cx| {
                match loaded {
                    Ok((runtime, subscription, state, bridge, plugins)) => {
                        view.state = state;
                        if view.permission_mode != permission_mode {
                            runtime.set_permission_mode(view.permission_mode);
                        }
                        view.attach_plugins(plugins, window, cx);
                        view.subscribe_runtime(runtime, subscription, window, cx);
                        if view.runtime.is_some() {
                            view.attach_bridge(bridge, window, cx);
                        }
                        view.restore_startup_session(window, cx);
                        #[cfg(target_os = "macos")]
                        view.preload_bot_web(window);
                        view.detect_runners(cx);
                    }
                    Err(error) => {
                        view.startup_error = Some(format!("打开本地数据失败：{error}").into());
                    }
                }
                cx.notify();
            });
            // 冷启动时先恢复会话和 Bot 标签，再消费已排队的点击。
            while let Ok(action) = notification_actions.recv().await {
                if view
                    .update_in(cx, |view, window, cx| {
                        view.open_notification(action, window, cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        view
    }

    fn restore_startup_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.state.active().map(|row| row.session.id.clone()) {
            if self.view == View::Command {
                self.open_unread_session(cx);
            }
            if self.conversation_visible()
                && !self.open_overlays.contains("plugin-modal")
                && !self.open_overlays.contains("plugin-dialog")
                && self.plugins.dialog.is_none()
            {
                self.focus_composer(window, cx);
            } else {
                self.draft(&id, window, cx);
            }
        } else if self.view == View::Command {
            self.begin_session(window, cx);
        }
    }

    fn open_notification(
        &mut self,
        action: NotificationAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            NotificationAction::Plugin(callback) => {
                self.open_plugin_notification(callback, window, cx)
            }
            NotificationAction::OpenSession(id) => self.select_session(&id, window, cx),
            NotificationAction::OpenBotWeb(id) => {
                #[cfg(any(target_os = "macos", test))]
                {
                    self.select_bot_web(&id, window, cx);
                    self.unread_bot_webs.remove(&id);
                }
                #[cfg(not(any(target_os = "macos", test)))]
                drop(id);
            }
        }
        // 通知通道唤醒 GPUI 主线程，在这里完成 AppKit 激活和窗口恢复。
        cx.activate(true);
        #[cfg(target_os = "macos")]
        if let Some(native) =
            crate::webview::gpui_native_view(window).and_then(|view| view.window())
        {
            if native.isMiniaturized() {
                native.deminiaturize(None);
            }
        }
        window.activate_window();
        cx.notify();
    }

    fn loading(
        window: &mut Window,
        cx: &mut Context<Self>,
        view: View,
        plugin_panel_open: bool,
    ) -> Self {
        // 视图切换或没有输入焦点时也要响应窗口快捷键。原生网页持有焦点时由 WebKit 接收。
        let window_id = window.window_handle().window_id();
        let weak_view = cx.weak_entity();
        let window_keystrokes = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != window_id {
                return;
            }
            let _ = weak_view.update(cx, |view, cx| {
                if event.keystroke.key == "escape" && view.shell_drag.take().is_some() {
                    cx.notify();
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if view.intercept_plugin_overlay_key(event, window, cx) {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                let key = &event.keystroke;
                if key.modifiers.platform
                    && !key.modifiers.alt
                    && !key.modifiers.shift
                    && !key.modifiers.control
                    && !view.open_overlays.contains("plugin-modal")
                    && view.plugins.dialog.is_none()
                {
                    match key.key.as_str() {
                        "n" => view.begin_session(window, cx),
                        "," | "4" => view.show_view(View::Settings, window, cx),
                        "1" => view.show_view(View::Command, window, cx),
                        "2" => view.show_view(View::BotWeb, window, cx),
                        "3" => view.show_view(View::Plugins, window, cx),
                        "\\" => view.toggle_sidebar(cx),
                        _ => return,
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
        });
        let workspace_path = cx.new(|cx| InputState::new(window, cx).placeholder("输入目录路径"));
        cx.subscribe_in(
            &workspace_path,
            window,
            |view, _, event, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } if view.show_workspace_path => {
                    view.add_typed_workspace(window, cx);
                }
                _ => {}
            },
        )
        .detach();
        let workspace_group_name = cx.new(|cx| InputState::new(window, cx).placeholder("分组名称"));
        cx.subscribe_in(
            &workspace_group_name,
            window,
            |view, _, event, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter {
                    secondary: false,
                    shift: false,
                } => view.save_workspace_group(window, cx),
                _ => {}
            },
        )
        .detach();
        motion::LoopClock::install(window, cx);
        cx.observe_window_activation(window, |view, window, cx| {
            if !window.is_window_active() && view.shell_drag.take().is_some() {
                cx.notify();
            }
            if window.is_window_active() {
                gpui_kit::base::apply_system_reduce_motion(cx);
                #[cfg(any(target_os = "macos", test))]
                view.clear_active_bot_web_unread(window, cx);
                if view.conversation_visible() && view.open_unread_session(cx) {
                    cx.notify();
                }
            }
        })
        .detach();

        let updater = crate::updater::Updater::new();
        let update_source = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("HTTPS 清单地址")
                .default_value(updater.custom_url().unwrap_or_default().to_owned())
        });
        Self {
            #[cfg(test)]
            render_count: 0,
            updater,
            update_events: None,
            update_source,
            update_source_open: false,
            #[cfg(target_os = "macos")]
            embed_webviews: Default::default(),
            #[cfg(target_os = "macos")]
            quick_look: None,
            #[cfg(target_os = "macos")]
            plugin_webview: Default::default(),
            runtime: None,
            _runtime_events: None,
            startup_error: None,
            state: ConsoleState::default(),
            bridge: BridgeState::default(),
            view,
            rail_order: DEFAULT_RAIL_ORDER.map(RailItem::BuiltIn).to_vec(),
            rail_scroll: ScrollHandle::new(),
            draft_return_session: None,
            session_draft: None,
            parked_drafts: HashMap::new(),
            last_draft_options: None,
            composer_picker: PickerState::default(),
            title_picker: PickerState::default(),
            generating_titles: HashSet::new(),
            model_picker: None,
            workspace_path,
            show_workspace_path: false,
            workspace_group_name,
            workspace_group_edit: None,
            active_sidebar_drag: None,
            collapsed_workspaces: HashSet::new(),
            collapsed_workspace_groups: HashSet::new(),
            sidebar_collapse_preferences: Default::default(),
            workspace_session_limits: HashMap::new(),
            sidebar_scroll: ScrollHandle::new(),
            locate_scroll_target: None,
            located_session: None,
            locate_generation: 0,
            locate_timer: None,
            show_sessions_in_sidebar: false,
            sidebar_width: SIDEBAR_WIDTH - GAP,
            shell_drag: None,
            promoted_modal: None,
            surface_morph: Default::default(),
            web_drag_handles: Default::default(),
            collapsed_sidebars: HashSet::new(),
            session_sort_mode: SessionSortMode::default(),
            sidebar_order: session::SidebarOrder::default(),
            follow_up_mode: FollowUpMode::default(),
            permission_mode: PermissionMode::default(),
            system_permissions: None,
            checking_permissions: false,
            accent_picker: settings::AccentPicker::new(window, cx),
            settings_section: SettingsSection::default(),
            attachment_status: Default::default(),
            settings_scroll: ScrollHandle::new(),
            settings_plugin_target: None,
            workspace_session_order: WorkspaceSessionOrder::new(),
            open_overlays: HashSet::new(),
            open_session_menu: None,
            open_workspace_menu: None,
            open_workspace_group_menu: None,
            session_turn_limits: HashMap::new(),
            drafts: HashMap::new(),
            slash_composer: slash_composer::SlashComposer::default(),
            draft_images: HashMap::new(),
            submitting_images: HashSet::new(),
            pending_removals: HashSet::new(),
            question_drafts: HashMap::new(),
            expanded_events: HashMap::new(),
            inline_diffs: Default::default(),
            turn_minimap: RefCell::default(),
            thumbnails: Rc::default(),
            session_viewports: HashMap::new(),
            recent_session_views: Vec::new(),
            session_reading_anchors: SessionReadingAnchors::new(),
            reading_anchor_write: None,
            timeline_focus: cx.focus_handle(),
            _window_keystrokes: window_keystrokes,
            plugin_panel_open,
            web_sessions_collapsed: false,
            notifications: NotificationManager::default(),
            unread_bot_webs: HashSet::new(),
            #[cfg(any(target_os = "macos", test))]
            bot_web: bot_web::BotWebState::new(),
            plugins: PluginsState::default(),
            toast: None,
            toast_timer: None,
        }
    }

    fn subscribe_runtime(
        &mut self,
        runtime: Arc<TetherRuntime>,
        subscription: mpsc::Receiver<RuntimeEvent>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let plugins = self
            .plugins
            .worker
            .as_ref()
            .map(PluginWorker::relay_runtime_events);
        let receive = match bridge_runtime_events(subscription, move |event| {
            if let Some(relay) = &plugins {
                relay(event);
            }
        }) {
            Ok(receive) => receive,
            Err(error) => {
                self.startup_error = Some(format!("订阅运行时事件失败：{error}").into());
                return;
            }
        };
        let permission_mode = runtime.permission_mode();
        if self.permission_mode != permission_mode {
            self.apply_permission_mode(permission_mode);
        }
        self.runtime = Some(runtime);
        self._runtime_events = Some(cx.spawn_in(window, async move |view, cx| {
            while let Ok(first) = receive.recv().await {
                let events = desktop_batch(first, &receive, cx.background_executor()).await;
                if view
                    .update_in(cx, |view, window, cx| {
                        view.sync_events(events.into_iter(), window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn sync_events(
        &mut self,
        events: impl Iterator<Item = RuntimeEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.runtime.clone().expect("已订阅运行时");
        let conversation_visible = self.conversation_visible();
        let app_active = window.is_window_active();
        let mut reading_anchors_changed = false;
        let mut workspaces_changed = false;
        let mut runners_changed = false;
        let mut order_changed = false;
        let mut permission_mode_changed = false;
        let mut replacement_candidates = None;
        let mut ui_changed = false;
        for event in events {
            if matches!(event, RuntimeEvent::PermissionModeUpdated { .. }) {
                permission_mode_changed = true;
                continue;
            }
            runners_changed |= matches!(&event, RuntimeEvent::RunnerListUpdated(_));
            workspaces_changed |= matches!(&event, RuntimeEvent::WorkspaceChanged);
            if let RuntimeEvent::SessionDeleted(id) = &event {
                if let Some(row) = self
                    .state
                    .active()
                    .filter(|row| self.view == View::Command && row.session.id == *id)
                {
                    replacement_candidates =
                        Some(self.session_replacement_candidates(&row.session));
                }
                self.expanded_events.retain(|_, session| session != id);
                self.drafts.remove(id);
                self.draft_images.remove(id);
                self.question_drafts.remove(id);
                self.session_turn_limits.remove(id);
                self.session_viewports.remove(id);
                self.recent_session_views.retain(|session| session != id);
                reading_anchors_changed |= self.session_reading_anchors.remove(id).is_some();
                if self.open_session_menu.as_ref() == Some(id) {
                    self.open_session_menu = None;
                    ui_changed = true;
                    Self::restore_session_menu_focus(window, cx);
                }
                self.workspace_session_order.retain(|_, order| {
                    let count = order.len();
                    order.retain(|session_id| session_id != id);
                    order_changed |= order.len() != count;
                    !order.is_empty()
                });
            }
            let notification = match &event {
                RuntimeEvent::SessionEventAppended(event) => match event.kind {
                    SessionEventKind::Completed { .. } => Some((
                        &event.session_id,
                        event.request_id.as_deref(),
                        SessionNotificationEvent::Completed,
                    )),
                    SessionEventKind::Failed { .. } => Some((
                        &event.session_id,
                        event.request_id.as_deref(),
                        SessionNotificationEvent::Failed,
                    )),
                    _ => None,
                },
                RuntimeEvent::QuestionUpdated {
                    session_id,
                    question,
                } => {
                    if self.question_drafts.get(session_id).is_some_and(|draft| {
                        question
                            .as_ref()
                            .is_none_or(|question| draft.question_id != question.question_id)
                    }) {
                        self.question_drafts.remove(session_id);
                    }
                    question.as_ref().map(|q| {
                        (
                            session_id,
                            Some(q.request_id.as_str()),
                            SessionNotificationEvent::Question,
                        )
                    })
                }
                RuntimeEvent::ApprovalUpdated {
                    session_id,
                    approval,
                } => approval.as_ref().map(|a| {
                    (
                        session_id,
                        Some(a.request_id.as_str()),
                        SessionNotificationEvent::Approval,
                    )
                }),
                _ => None,
            };
            if let Some((session_id, ..)) = notification {
                order_changed |= self.promote_workspace_session(session_id);
            }
            if let Some((session_id, request_id, event_kind)) =
                notification.filter(|(session_id, ..)| {
                    should_notify_session(
                        self.notifications.enabled(),
                        app_active,
                        conversation_visible,
                        self.state.active().map(|row| row.session.id.as_str()),
                        session_id,
                    )
                })
            {
                if let Some(row) = self
                    .state
                    .sessions
                    .iter()
                    .find(|row| &row.session.id == session_id)
                {
                    let runner = self.state.runner_display_name(&row.session.runner_id);
                    let title = &row.session.title;
                    let payload = match &event {
                        RuntimeEvent::SessionEventAppended(event) => {
                            format_session_notification(session_id, runner, title, &event.kind)
                        }
                        RuntimeEvent::QuestionUpdated {
                            question: Some(question),
                            ..
                        } => Some(format_question_notification(
                            session_id, runner, title, question,
                        )),
                        RuntimeEvent::ApprovalUpdated {
                            approval: Some(approval),
                            ..
                        } => Some(format_approval_notification(runner, title, approval)),
                        _ => None,
                    };
                    if let Some(mut payload) = payload {
                        let active_plugin_view = match &self.view {
                            View::Plugin(id) => Some(id.as_str()),
                            _ => None,
                        };
                        if self.plugins.route_session_notification(
                            session_id,
                            request_id,
                            event_kind,
                            app_active,
                            active_plugin_view,
                            &mut payload,
                        ) {
                            self.notifications.send(payload);
                        }
                    }
                }
            }
            let visible_failure = match &event {
                RuntimeEvent::SessionEventAppended(event)
                    if conversation_visible
                        && self
                            .state
                            .active()
                            .is_some_and(|row| row.session.id == event.session_id) =>
                {
                    if let tether_core::SessionEventKind::Failed { message } = &event.kind {
                        Some(format!("执行失败：{message}"))
                    } else {
                        None
                    }
                }
                RuntimeEvent::RequestPersistenceFailed {
                    session_id,
                    message,
                    ..
                } if conversation_visible
                    && self
                        .state
                        .active()
                        .is_some_and(|row| &row.session.id == session_id) =>
                {
                    Some(format!("保存结果失败：{message}"))
                }
                RuntimeEvent::QueueStartFailed {
                    session_id,
                    message,
                } if conversation_visible
                    && self
                        .state
                        .active()
                        .is_some_and(|row| &row.session.id == session_id) =>
                {
                    Some(format!("待发消息发送失败：{message}"))
                }
                _ => None,
            };
            match self
                .state
                .apply_window_event(&runtime, event, conversation_visible, app_active)
            {
                Ok(changed) => ui_changed |= changed,
                Err(error) => {
                    self.toast(ToastKind::Warning, format!("更新工作区失败：{error}"), cx)
                }
            }
            if let Some(message) = visible_failure {
                self.toast(ToastKind::Warning, message, cx);
            }
        }
        if permission_mode_changed {
            // 设置页也可直接写入权限，应用事件时读取内核的最新值。
            let mode = runtime.permission_mode();
            if self.permission_mode != mode {
                self.apply_permission_mode(mode);
                ui_changed = true;
            }
        }
        // 未读状态主要由桌面维护。应用即使在重新打开该会话前退出，也应跳到最新。
        if ui_changed {
            for row in self.state.sessions.iter().filter(|row| row.session.unread) {
                if let Some(anchor @ ReadingAnchor::Turn(_)) =
                    self.session_reading_anchors.get_mut(&row.session.id)
                {
                    *anchor = ReadingAnchor::Latest;
                    reading_anchors_changed = true;
                }
            }
        }
        if runners_changed {
            self.validate_draft_options();
        }
        if let Some(candidates) = replacement_candidates {
            if let Some(id) = candidates
                .into_iter()
                .find(|id| self.state.sessions.iter().any(|row| row.session.id == *id))
                .or_else(|| {
                    self.state
                        .sessions
                        .first()
                        .map(|row| row.session.id.clone())
                })
            {
                self.select_session(&id, window, cx);
            } else {
                self.begin_session(window, cx);
            }
        }
        if workspaces_changed {
            self.prune_workspace_drafts();
            let workspace_exists = |id: &String| {
                self.state
                    .workspaces
                    .iter()
                    .any(|workspace| workspace.id == *id)
            };
            let session_exists =
                |id: &String| self.state.sessions.iter().any(|row| row.session.id == *id);
            let draft_exists = |id: &String| {
                self.session_draft
                    .iter()
                    .chain(self.parked_drafts.values())
                    .any(|draft| draft.id == *id)
                    || session_exists(id)
            };
            if self
                .open_workspace_menu
                .as_ref()
                .is_some_and(|id| !workspace_exists(id))
            {
                self.open_workspace_menu = None;
            }
            let collapsed_workspace_count = self.collapsed_workspaces.len();
            self.collapsed_workspaces.retain(workspace_exists);
            let group_exists = |id: &String| {
                self.state
                    .workspace_groups
                    .iter()
                    .any(|group| group.id == *id)
            };
            let collapsed_group_count = self.collapsed_workspace_groups.len();
            self.collapsed_workspace_groups.retain(group_exists);
            if self
                .open_workspace_group_menu
                .as_ref()
                .is_some_and(|id| !group_exists(id))
            {
                self.open_workspace_group_menu = None;
            }
            if let Some(WorkspaceGroupEdit::Rename(id)) = &self.workspace_group_edit {
                if !group_exists(id) {
                    self.workspace_group_edit = None;
                }
            }
            self.workspace_session_limits
                .retain(|id, _| workspace_exists(id));
            self.session_turn_limits.retain(|id, _| session_exists(id));
            self.session_viewports.retain(|id, _| session_exists(id));
            self.recent_session_views.retain(|id| session_exists(id));
            let anchor_count = self.session_reading_anchors.len();
            self.session_reading_anchors
                .retain(|id, _| session_exists(id));
            reading_anchors_changed |= anchor_count != self.session_reading_anchors.len();
            self.expanded_events
                .retain(|_, session| session_exists(session));
            self.drafts.retain(|id, _| draft_exists(id));
            self.draft_images.retain(|id, _| draft_exists(id));
            self.question_drafts.retain(|id, _| session_exists(id));
            if self
                .open_session_menu
                .as_ref()
                .is_some_and(|id| !session_exists(id))
            {
                self.open_session_menu = None;
                Self::restore_session_menu_focus(window, cx);
            }
            let workspace_count = self.workspace_session_order.len();
            self.workspace_session_order
                .retain(|id, _| workspace_exists(id));
            order_changed |= workspace_count != self.workspace_session_order.len();
            if collapsed_workspace_count != self.collapsed_workspaces.len()
                || collapsed_group_count != self.collapsed_workspace_groups.len()
            {
                self.persist_sidebar_collapse();
            }
            if self.view == View::Command
                && self.plugins.tabs(&self.view).active.is_none()
                && self.state.active().is_none()
                && self.session_draft.is_none()
            {
                self.begin_session(window, cx);
            }
        }
        if order_changed {
            self.persist_session_order();
        }
        if reading_anchors_changed {
            self.schedule_reading_anchor_write(cx);
        }
        if ui_changed || order_changed {
            cx.notify();
        }
    }

    fn detect_runners(&mut self, cx: &mut Context<Self>) {
        if let Some(runtime) = self.runtime.clone().filter(|_| !self.state.detecting) {
            self.state.detecting = true;
            cx.background_spawn(async move {
                runtime.detect_runners();
            })
            .detach();
            cx.notify();
        }
    }

    fn conversation_visible(&self) -> bool {
        self.view == View::Command
            && self.plugins.tabs(&self.view).active.is_none()
            && self.state.active().is_some()
    }

    fn composer_id(&self) -> Option<&str> {
        if self.view != View::Command || self.plugins.tabs(&self.view).active.is_some() {
            return None;
        }
        self.state
            .active()
            .map(|row| row.session.id.as_str())
            .or_else(|| self.session_draft.as_ref().map(|draft| draft.id.as_str()))
    }

    fn session_list_visible(&self) -> bool {
        if self.collapsed_sidebars.contains(&self.view) {
            return false;
        }
        if self.show_sessions_in_sidebar {
            return true;
        }
        match &self.view {
            View::Settings | View::Plugins => false,
            View::Plugin(id) => {
                self.plugins.sidebar_mode(id) == tether_plugins::SidebarMode::Sessions
            }
            View::BotWeb => !self.web_sessions_collapsed,
            View::Command => true,
        }
    }

    #[cfg(all(target_os = "macos", test))]
    fn toggle_web_sessions(&mut self, cx: &mut Context<Self>) {
        self.web_sessions_collapsed = !self.web_sessions_collapsed;
        cx.notify();
    }

    fn set_overlay_open(
        &mut self,
        key: impl Into<SharedString>,
        open: bool,
        cx: &mut Context<Self>,
    ) {
        let was_empty = self.open_overlays.is_empty();
        if open {
            self.open_overlays.insert(key.into());
        } else {
            self.open_overlays.remove(&key.into());
        }
        if was_empty != self.open_overlays.is_empty() {
            cx.notify();
        }
    }

    fn clear_overlay_on_menu_release(
        view: WeakEntity<Self>,
        key: impl Into<SharedString>,
        cx: &Context<PopupMenu>,
    ) {
        let key = key.into();
        // 执行器或插件更新可能在菜单打开时移除触发按钮，跳过关闭回调。
        cx.on_release(move |_, cx| {
            let _ = view.update(cx, |view, cx| view.set_overlay_open(key, false, cx));
        })
        .detach();
    }

    fn set_view(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        self.trim_session_views(cx);
        self.change_view(view, window, cx);
        #[cfg(target_os = "macos")]
        self.sync_plugin_webview(window, cx);
    }

    // 标签缩回右栏时，等视图和右栏同时就位后再同步唯一的原生页面。
    fn change_view(&mut self, view: View, _window: &mut Window, cx: &mut Context<Self>) {
        if view != self.view {
            self.shell_drag = None;
            self.promoted_modal = None;
            self.close_plugin_modal(_window, cx);
        }
        #[cfg(target_os = "macos")]
        if view == View::BotWeb && self.view != View::BotWeb {
            _window.blur(cx);
        }
        if view != self.view {
            self.show_sessions_in_sidebar = false;
            self.workspace_group_edit = None;
            self.switch_view_panel(&view, cx);
        }
        self.close_model_picker(_window, cx, false);
        self.view = view.clone();
        if let Some(tab) = self.plugins.tabs(&view).active.clone() {
            self.select_webview_slot(&tab, tether_plugins::PluginSlot::CommandTab, cx);
        } else if let View::Plugin(id) = &view {
            self.select_webview_slot(id, tether_plugins::PluginSlot::MainView, cx);
        }
        self.open_overlays.retain(|key| {
            matches!(
                key.as_str(),
                "plugin-system-popover"
                    | "plugin-popover"
                    | "plugin-dialog"
                    | "plugin-right-panel"
                    | "plugin-modal"
            )
        });
        self.open_session_menu = None;
        self.open_workspace_menu = None;
        self.open_workspace_group_menu = None;
        #[cfg(any(target_os = "macos", test))]
        self.clear_active_bot_web_unread(_window, cx);
        #[cfg(target_os = "macos")]
        if view != View::BotWeb {
            self.bot_web.hide(_window, view);
        }
        cx.notify();
    }

    fn sidebar_hidden(&self) -> bool {
        if self.view == View::BotWeb {
            self.web_sessions_collapsed
        } else {
            self.collapsed_sidebars.contains(&self.view)
        }
    }

    fn has_sidebar(&self) -> bool {
        self.show_sessions_in_sidebar
            || match &self.view {
                View::Command | View::Settings | View::BotWeb => true,
                View::Plugin(id) => {
                    self.plugins.sidebar_mode(id) != tether_plugins::SidebarMode::None
                }
                View::Plugins => false,
            }
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.shell_drag = None;
        if self.view == View::BotWeb {
            self.web_sessions_collapsed = !self.web_sessions_collapsed;
        } else if !self.collapsed_sidebars.remove(&self.view) {
            if self.has_sidebar() {
                self.collapsed_sidebars.insert(self.view.clone());
            } else {
                self.show_sessions_in_sidebar = true;
            }
        }
        cx.notify();
    }

    fn sidebar_extent(&self) -> f32 {
        if self.sidebar_hidden() || !self.has_sidebar() {
            return 0.;
        }
        self.shell_drag
            .as_ref()
            .filter(|drag| drag.edge == Edge::Sidebar)
            .map_or(self.sidebar_width, ShellDrag::visual)
            + GAP
    }

    fn left_chrome_width(&self) -> Pixels {
        px(GAP + RAIL_WIDTH + self.sidebar_extent())
    }

    fn panel_limit(&self, window: &Window) -> f32 {
        let available = f32::from(window.viewport_size().width - self.left_chrome_width()) - GAP;
        (available * 0.60).floor().clamp(260., 600.)
    }

    fn clamp_panel_width(&self, width: Pixels, window: &Window) -> Pixels {
        width.clamp(px(260.), px(self.panel_limit(window)))
    }

    fn right_panel_width(&self, window: &Window) -> Pixels {
        if let Some(drag) = self
            .shell_drag
            .as_ref()
            .filter(|d| matches!(d.edge, Edge::Panel { .. }))
        {
            return px(drag.visual());
        }
        self.clamp_panel_width(self.plugins.preferred_panel_width(&self.view), window)
    }

    fn effective_right_panel_mode(&self, window: &Window) -> RightPanelMode {
        // 同一次拖动中固定停靠关系，避免主列宽度在临界点来回跳一个面板宽度。
        if let Some(ShellDrag {
            edge: Edge::Panel { docked, .. },
            ..
        }) = &self.shell_drag
        {
            return if *docked {
                RightPanelMode::Docked
            } else {
                RightPanelMode::Overlay
            };
        }
        if window.viewport_size().width
            - self.left_chrome_width()
            - self.right_panel_width(window)
            - px(GAP)
            >= px(MIN_MAIN_WIDTH)
        {
            RightPanelMode::Docked
        } else {
            RightPanelMode::Overlay
        }
    }

    fn edge_handle(&self, edge: Edge, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let (name, width, tip) = match &edge {
            Edge::Sidebar => (
                "sidebar-resize",
                self.sidebar_width,
                "拖动调整侧栏宽度，双击复原",
            ),
            Edge::Card { .. } => (
                "card-resize",
                if self.surface_morph.active() {
                    self.surface_morph.geometry.bounds.size.width.into()
                } else {
                    self.card_width(window).into()
                },
                "拖动调整浮卡宽度，双击复原",
            ),
            Edge::Panel { .. } => (
                "panel-resize",
                if self.surface_morph.active() && self.shell_drag.is_none() {
                    f32::from(self.surface_morph.geometry.bounds.size.width)
                } else {
                    f32::from(self.right_panel_width(window))
                },
                "拖动调整右栏宽度，双击复原",
            ),
            Edge::Morph {
                plugin,
                entry,
                to: tether_plugins::SurfaceMode::Tab,
                ..
            } => (
                "surface-grip",
                0.,
                if self.entry_expands_in_modal(plugin, entry) {
                    "向下拖动或双击在当前视图全屏查看"
                } else {
                    "向下拖动或双击移至标签栏"
                },
            ),
            Edge::Morph {
                to: tether_plugins::SurfaceMode::Panel,
                ..
            } => ("surface-grip", 0., "向下拖动或双击展开为右侧区块"),
            Edge::Morph { .. } => ("surface-grip", 0., "向上拖动收折为悬浮小卡片"),
        };
        let vertical = matches!(edge, Edge::Morph { .. });
        let p = Palette::current(cx);
        let active = self.shell_drag.as_ref().filter(|drag| drag.edge == edge);
        let stretching = active.is_some_and(|drag| match &drag.edge {
            Edge::Sidebar => drag.initial + drag.delta < 200.,
            Edge::Card { limit, tab, .. } | Edge::Panel { limit, tab, .. } => {
                tab.is_some() && drag.initial + drag.delta > limit.max(drag.initial)
            }
            Edge::Morph { .. } => drag.armed(),
        });
        let grip = p.text_secondary.opacity(0.32);
        let color = if stretching {
            p.accent
        } else if vertical && p.is_dark {
            p.text_secondary.opacity(0.38)
        } else if vertical {
            p.control_border
        } else if active.is_some() {
            grip
        } else {
            transparent_black()
        };
        h_flex()
            .id(name)
            .group(name)
            .when(
                edge != Edge::Sidebar && self.plugin_webview_target().is_some(),
                |el| {
                    let handles = self.web_drag_handles.clone();
                    el.child(
                        canvas(
                            move |bounds, _, _| handles.borrow_mut().push(bounds),
                            |_, _, _, _| (),
                        )
                        .absolute()
                        .inset_0(),
                    )
                },
            )
            .debug_selector(move || name.into())
            .flex_shrink_0()
            .justify_center()
            .cursor(if vertical {
                CursorStyle::ResizeUpDown
            } else {
                CursorStyle::ResizeLeftRight
            })
            .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
            .when_else(
                vertical,
                |handle| handle.h(px(18.)).w_full(),
                |handle| handle.w(px(GAP)).h_full(),
            )
            .child(div().rounded_full().bg(color).when_else(
                vertical,
                |d| d.w(px(42.)).h(px(4.)).hover(|s| s.bg(p.accent)),
                |d| {
                    d.w(px(3.))
                        .h(px(36.))
                        .when(active.is_none(), |d| d.group_hover(name, |s| s.bg(grip)))
                },
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    view.shell_drag = Some(ShellDrag {
                        edge: edge.clone(),
                        start: event.position,
                        double_click: event.click_count == 2,
                        initial: width,
                        delta: 0.,
                    });
                    cx.notify();
                }),
            )
    }

    fn plugin_panel_visible(&self, _window: &Window) -> bool {
        self.panel_open() && self.plugins.right_panel_target(&self.view).is_some()
    }

    fn show_view(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        let resume_tab =
            self.view != View::Command && self.plugins.tabs(&View::Command).active.is_some();
        if view == View::Command && !resume_tab {
            self.plugins.select_session_tab();
        }
        self.set_view(view.clone(), window, cx);
        if view == View::Command && !resume_tab {
            if self.state.active().is_some() || self.session_draft.is_some() {
                self.open_unread_session(cx);
                self.focus_composer(window, cx);
            } else {
                self.begin_session(window, cx);
            }
        }
        if view == View::Settings {
            self.ensure_bridge_loaded(window, cx);
            self.refresh_system_permissions(cx);
        }
    }

    fn open_unread_session(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(row) = self.state.active_mut().filter(|row| row.session.unread) else {
            return false;
        };
        row.session.unread = false;
        let id = row.session.id.clone();
        self.session_viewports.remove(&id);
        self.record_session_reading_anchor(&id, ReadingAnchor::Latest, cx);
        true
    }

    fn record_session_reading_anchor(
        &mut self,
        id: &str,
        anchor: ReadingAnchor,
        cx: &mut Context<Self>,
    ) {
        if self.session_reading_anchors.get(id) != Some(&anchor) {
            self.session_reading_anchors.insert(id.to_owned(), anchor);
            self.schedule_reading_anchor_write(cx);
        }
    }

    fn reorder_rail_item(&mut self, dragged: &RailItem, target: &RailItem, cx: &mut Context<Self>) {
        let mut order = merge_rail_order(
            &self.rail_order,
            self.plugins.rail_entries().map(|(id, _)| id),
        );
        if !reorder_rail(&mut order, dragged, target) {
            return;
        }
        self.rail_order = order;
        #[cfg(all(target_os = "macos", not(test)))]
        // SAFETY: NSString 是 NSUserDefaults 支持的属性列表值。
        unsafe {
            NSUserDefaults::standardUserDefaults().setObject_forKey(
                Some(&NSString::from_str(&serialize_rail_order(&self.rail_order))),
                &NSString::from_str(RAIL_ORDER_KEY),
            );
        }
        cx.notify();
    }

    fn persist_sidebar_collapse(&self) {
        self.sidebar_collapse_preferences
            .save(&self.collapsed_workspaces, &self.collapsed_workspace_groups);
    }

    fn persist_session_order(&self) {
        #[cfg(all(target_os = "macos", not(test)))]
        // SAFETY: 两个值均为 NSUserDefaults 支持的 NSString。
        unsafe {
            let defaults = NSUserDefaults::standardUserDefaults();
            defaults.setObject_forKey(
                Some(&NSString::from_str(self.session_sort_mode.serialize())),
                &NSString::from_str(SESSION_SORT_MODE_KEY),
            );
            defaults.setObject_forKey(
                Some(&NSString::from_str(
                    &session::serialize_workspace_session_order(&self.workspace_session_order),
                )),
                &NSString::from_str(WORKSPACE_SESSION_ORDER_KEY),
            );
        }
    }

    fn morph_offset(
        &self,
        mode: tether_plugins::SurfaceMode,
        window: &mut Window,
        cx: &mut App,
    ) -> f32 {
        let drag = self
            .shell_drag
            .as_ref()
            .filter(|d| matches!(d.edge,Edge::Morph{from,..} if mode==from));
        let distance = if self.surface_morph.active() {
            0.
        } else {
            drag.map_or(0., ShellDrag::visual)
        };
        gpui_kit::base::motion::spring(
            if mode == tether_plugins::SurfaceMode::Card {
                "card-height"
            } else {
                "panel-height"
            },
            px(distance),
            if self.surface_morph.reset || drag.is_some() || cx.reduce_motion() {
                gpui_kit::base::motion::Spring::new(Duration::ZERO)
            } else {
                cx.theme().motion_tokens().spring_move
            },
            window,
            cx,
        )
        .max(px(0.))
        .into()
    }

    fn chrome(&self, tools: Option<Div>) -> Div {
        h_flex()
            .h(px(CHROME_TOP))
            .flex_shrink_0()
            .mx(px(GAP))
            .mt(px(TOP_INSET))
            .pl(px(78.))
            .pr(px(10.))
            .gap_2()
            .debug_selector(|| "window-chrome".into())
            .child(div().flex_1().min_w(px(20.)))
            .children(tools.map(|row| {
                row.min_w_0()
                    .max_w_full()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default())
            }))
    }

    fn rail(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let compact_tooltips = self.view == View::BotWeb && self.web_sessions_collapsed;
        let plugins: BTreeMap<_, _> = self.plugins.rail_entries().collect();
        let order: Vec<_> = merge_rail_order(&self.rail_order, plugins.keys().copied())
            .into_iter()
            .filter(|item| match item {
                RailItem::BuiltIn(_) => true,
                RailItem::Plugin(id) => plugins.contains_key(id.as_str()),
            })
            .collect();
        let collapsed = self.sidebar_hidden();
        let reveal = gpui_kit::base::motion::spring(
            "rail-restore-slot",
            if collapsed { px(43.) } else { px(0.) },
            gpui_kit::base::motion::Spring::new(Duration::from_millis(245)).with_damping(0.68),
            window,
            cx,
        )
        .max(px(0.));
        let rail_height = window.viewport_size().height - px(ISLAND_TOP + GAP + 2.);
        let top = order
            .iter()
            .position(|item| match item {
                RailItem::BuiltIn(view) => view.view() == self.view,
                RailItem::Plugin(id) => {
                    matches!(&self.view, View::Plugin(current) if current == id)
                }
            })
            .map_or(rail_height - px(46.), |index| {
                px(10. + index as f32 * 43.) + self.rail_scroll.offset().y
            });
        let indicator_visible = self.view == View::Settings
            || (top >= px(8.) && top + reveal + px(36.) <= rail_height - px(53.));
        let indicator = gpui_kit::base::motion::spring(
            "rail-selection-y",
            top,
            cx.theme().motion_tokens().spring_move,
            window,
            cx,
        );
        let indicator = if self.view == View::Settings {
            indicator
        } else {
            indicator + reveal
        };
        let selection = || {
            div()
                .absolute()
                .w(px(40.))
                .h(px(36.))
                .rounded_full()
                .bg(palette.selected_bg())
                .border_1()
                .border_color(palette.island_border)
                .shadow(palette::Elevation::Card.shadows(palette.is_dark))
        };
        let mut render_entry = |item: RailItem, slot: Option<usize>| {
            let has_update = item == RailItem::BuiltIn(BuiltInRailView::Settings)
                && self.updater.available.is_some();
            let (selector, title, icon, active, panel_plugin, unread, count, tone) = match &item {
                RailItem::BuiltIn(view) => (
                    format!("rail-item:{}", view.key()),
                    SharedString::from(if has_update {
                        "设置（有可用更新）"
                    } else {
                        view.title()
                    }),
                    view.icon(),
                    self.view == view.view(),
                    None,
                    has_update
                        || *view == BuiltInRailView::BotWeb && !self.unread_bot_webs.is_empty(),
                    0,
                    None,
                ),
                RailItem::Plugin(id) => {
                    let (entry, badge) = plugins[id.as_str()];
                    let panel = entry.target == RailTarget::RightPanel;
                    let active = if panel {
                        self.plugin_panel_visible(window)
                            && self.plugins.visible_panel_id() == Some(id.as_str())
                    } else {
                        matches!(&self.view, View::Plugin(current) if current == id)
                    };
                    (
                        format!("plugin-rail:{id}"),
                        SharedString::from(
                            badge
                                .and_then(|b| b.tooltip.as_ref())
                                .unwrap_or(&entry.label)
                                .clone(),
                        ),
                        plugin_icon(&entry.icon).unwrap_or(AppIcon::Blocks),
                        active,
                        panel.then(|| id.clone()),
                        badge.is_some_and(|badge| badge.dot),
                        badge.map_or(0, |badge| badge.count),
                        badge.and_then(|b| b.tone.as_deref()),
                    )
                }
            };
            let color = plugin::tone_color(tone, cx).unwrap_or(palette.unread_dot);
            let badge = if count > 0 {
                Some(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .rounded(RADIUS_MICRO)
                        .bg(color)
                        .text_color(palette.accent_foreground)
                        .font_features(tabular_numbers())
                        .px_1()
                        .text_size(px(9.))
                        .line_height(px(12.))
                        .child(count.to_string()),
                )
            } else if unread {
                Some(
                    div()
                        .when(has_update, |dot| {
                            dot.debug_selector(|| "rail-update".into())
                        })
                        .when(item == RailItem::BuiltIn(BuiltInRailView::BotWeb), |dot| {
                            dot.debug_selector(|| "rail-unread:bot_web".into())
                        })
                        .absolute()
                        .top(px(4.))
                        .right(px(4.))
                        .size(px(8.))
                        .rounded_full()
                        .bg(color)
                        .border_1()
                        .border_color(palette.rail_bg),
                )
            } else {
                None
            };
            let foreground = if active {
                palette.accent_text
            } else {
                palette.text_secondary
            };
            let label = match &item {
                RailItem::BuiltIn(BuiltInRailView::BotWeb) if unread => {
                    "Bot 网页（有未读提醒）".into()
                }
                RailItem::Plugin(_) if count > 0 => format!("{title}（{count}）").into(),
                _ => title.clone(),
            };
            let destination = match &item {
                RailItem::BuiltIn(view) => view.view(),
                RailItem::Plugin(id) => View::Plugin(id.clone()),
            };
            let panel = panel_plugin.is_some();
            let button = quiet_button(
                Button::new(selector.clone())
                    .size(px(32.))
                    .rounded(px(16.))
                    .p_0()
                    .child(
                        h_flex()
                            .size_full()
                            .justify_center()
                            .child(Icon::new(icon).size(px(17.))),
                    )
                    .accessibility_label(label)
                    .when(!compact_tooltips, |button| {
                        button
                            .tooltip(title.clone())
                            .tooltip_placement(Placement::Right)
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !cx.has_active_drag() {
                            if let Some(id) = &panel_plugin {
                                if matches!(&this.view,View::Plugin(owner) if owner != id) {
                                    if this.plugins.right_panel_available(id) {
                                        this.open_inspector(id.clone(), cx);
                                    }
                                    return;
                                }
                                if !this.plugins.right_panel_allowed(id, &this.view) {
                                    let destination = [View::Command, View::Plugin(id.clone())]
                                        .into_iter()
                                        .find(|view| this.plugins.right_panel_allowed(id, view));
                                    let Some(destination) = destination else {
                                        return;
                                    };
                                    this.show_view(destination, window, cx);
                                }
                                this.plugins.right.panel_plugin = Some(id.clone());
                                this.set_plugin_panel_open(true, cx);
                            } else {
                                this.show_view(destination.clone(), window, cx);
                            }
                        }
                    })),
                selector.clone(),
                (transparent_black(), foreground),
                window,
                cx,
            )
            .into_any_element();
            let button = if panel {
                OverlayTrigger::wrap(button, &self.plugins.right_panel_triggers)
            } else {
                button
            };
            let pinned = slot.is_none();
            let entry = div()
                .id(format!("rail-entry:{selector}"))
                .debug_selector(|| selector.clone())
                .relative()
                .flex_shrink_0()
                .when(compact_tooltips, |this| {
                    this.tooltip(move |window, cx| {
                        // 原生网页覆盖主区，收起会话栏时提示留在图标条内。
                        let y = window.mouse_position().y + px(if pinned { -38. } else { 14. });
                        let origin = point(px(2.), y);
                        let tooltip = Tooltip::new(title.clone())
                            .m_0()
                            .w(px(50.))
                            .px_0p5()
                            .text_size(px(10.))
                            .build(window, cx);
                        cx.new(|_| RailTooltip { origin, tooltip }).into()
                    })
                })
                .when(panel && active, |entry| {
                    entry.child(selection().left(px(-4.)).top(px(-2.)))
                })
                .child(button)
                .children(badge);
            if let Some(slot_index) = slot {
                div()
                    .id(format!("rail-slot:{selector}"))
                    .debug_selector(|| format!("rail-slot:{slot_index}"))
                    .size(px(32.))
                    .flex_shrink_0()
                    .rounded(RADIUS_CONTROL)
                    .on_drag(
                        RailDrag {
                            item: item.clone(),
                            icon,
                        },
                        |drag, _, _, cx| cx.new(|_| RailDragPreview(drag.icon)),
                    )
                    .drag_over::<RailDrag>({
                        let item = item.clone();
                        move |style, drag, _, _| {
                            if drag.item == item {
                                style
                            } else {
                                style
                                    .border_1()
                                    .border_color(palette.accent)
                                    .bg(palette.selection())
                            }
                        }
                    })
                    .on_drop(cx.listener(move |this, drag: &RailDrag, _, cx| {
                        this.reorder_rail_item(&drag.item, &item, cx);
                    }))
                    .child(entry)
                    .into_any_element()
            } else {
                entry.into_any_element()
            }
        };
        let entries: Vec<_> = order
            .into_iter()
            .enumerate()
            .map(|(slot, item)| render_entry(item, Some(slot)))
            .collect();
        let settings = render_entry(RailItem::BuiltIn(BuiltInRailView::Settings), None);
        raised(
            v_flex()
                .debug_selector(|| "rail-island".into())
                .w(px(RAIL_ISLAND_WIDTH))
                .flex_shrink_0()
                .bg(palette.rail_bg),
            palette,
            17.,
            palette::Elevation::Card,
        )
        .when(indicator_visible, |rail| {
            rail.child(
                selection()
                    .debug_selector(|| "rail-selection".into())
                    .left(px(7.))
                    .top(indicator),
            )
        })
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .pt(px(12.) + reveal)
                .pb(px(12.))
                .gap(px(11.))
                .when(reveal > px(0.5), |rail| {
                    let amount = (f32::from(reveal) / 43.).min(1.);
                    rail.child(
                        h_flex()
                            .absolute()
                            .left(px(11.))
                            .top(px(12.))
                            .size(px(32.))
                            .justify_center()
                            .opacity(amount)
                            .child(
                                icon_button("expand-sidebar", AppIcon::PanelLeftOpen, "展开侧栏")
                                    .size(px(20. + 12. * amount))
                                    .debug_selector(|| "expand-sidebar".into())
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        if view.sidebar_hidden() {
                                            view.toggle_sidebar(cx)
                                        }
                                    })),
                            ),
                    )
                })
                .child(
                    v_flex()
                        .id("rail-items")
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .items_center()
                        .gap(px(11.))
                        .overflow_y_scroll()
                        .track_scroll(&self.rail_scroll)
                        .on_scroll(|_, window, _| window.refresh())
                        .children(entries),
                )
                .children(
                    self.plugin_header_actions(tether_plugins::HeaderActionPlacement::System, cx),
                )
                .child(settings),
        )
    }

    fn command_tools(&self, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let session = self.state.active();
        h_flex()
            .debug_selector(|| "command-header".into())
            .h(px(CHROME_TOP))
            .gap_2()
            .children(
                session
                    .filter(|row| Self::has_bot_source(&row.session))
                    .map(|row| self.session_metadata(&row.session, cx)),
            )
            .children(session.and_then(|row| {
                let entries = self.plugin_menu_entries(false);
                let id = row.session.id.clone();
                let view = cx.weak_entity();
                let overlay = view.clone();
                (!entries.is_empty()).then(|| {
                    icon_button("header-session-menu", AppIcon::Ellipsis, "更多会话操作")
                        .dropdown_menu(move |menu, _, cx| {
                            Self::clear_overlay_on_menu_release(
                                view.clone(),
                                "header-session-menu",
                                cx,
                            );
                            plugin::append_plugin_menu(
                                menu,
                                &entries,
                                serde_json::json!({"session_id":id}),
                                "session_menu",
                                &view,
                            )
                        })
                        .on_open_change(move |open, _, cx| {
                            let _ = overlay.update(cx, |v, cx| {
                                v.set_overlay_open("header-session-menu", *open, cx)
                            });
                        })
                })
            }))
            .children(
                self.plugin_header_actions(tether_plugins::HeaderActionPlacement::Context, cx),
            )
            .children(session.map(|_| {
                icon_button("terminal", AppIcon::SquareTerminal, "在系统终端打开")
                    .text_color(palette.text_secondary)
                    .on_click(cx.listener(|view, _, _, cx| view.open_terminal(cx)))
            }))
    }
}

struct RailDrag {
    item: RailItem,
    icon: AppIcon,
}

struct RailDragPreview(AppIcon);

impl Render for RailDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        h_flex()
            .relative()
            .left(px(6.))
            .size(px(32.))
            .justify_center()
            .rounded(RADIUS_CARD)
            .bg(palette.surface_bg)
            .shadow_sm()
            .text_color(palette.accent)
            .child(Icon::new(self.0).size(px(17.)))
    }
}

struct RailTooltip {
    origin: Point<Pixels>,
    tooltip: AnyView,
}

impl Render for RailTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        anchored().position(self.origin).child(self.tooltip.clone())
    }
}

impl Render for TetherWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        {
            self.render_count += 1;
        }
        self.clear_closing_toast_if_reduced(cx);
        self.validate_right_surface(window, cx);
        if self
            .shell_drag
            .as_ref()
            .is_some_and(|drag| !self.drag_valid(&drag.edge))
        {
            self.shell_drag = None;
        }
        #[cfg(target_os = "macos")]
        self.sync_plugin_webview(window, cx);
        let app_state = self.plugin_app_state(cx);
        if let Some(worker) = &mut self.plugins.worker {
            worker.push_app_state(app_state);
            worker.push_appearance(Palette::current(cx));
        }
        self.plugins.begin_frame(cx);
        #[cfg(target_os = "macos")]
        self.prune_removed_bot_pages();
        self.web_drag_handles.borrow_mut().clear();
        if let Some(picker) = &self.model_picker {
            picker.begin_frame();
        }
        let showing_web = self.view == View::BotWeb || self.plugin_webview_target().is_some();
        let show_panel = self.plugin_panel_visible(window);
        self.auto_open_plugin_popover(show_panel, window, cx);
        if show_panel && self.plugins.visible_panel_id().is_none() {
            self.plugins.right.panel_plugin = self
                .plugins
                .right_panel_target(&self.view)
                .map(str::to_owned);
        }
        let presented = self.presented_surface();
        let tracking_tab = presented
            .as_ref()
            .is_some_and(|(_, _, mode)| *mode == tether_plugins::SurfaceMode::Tab);
        self.surface_morph.begin(
            presented,
            self.plugins.worker.is_some()
                && self.startup_error.is_none()
                && self.plugins.error.is_none(),
            self.shell_drag.as_ref(),
            window,
            cx,
        );
        let reset = self.surface_morph.reset;
        if reset {
            self.plugins.exiting_panel = None;
            self.set_overlay_open(
                "plugin-popover",
                self.plugins.right.popover.is_some()
                    && !Self::popover_can_dock(window, self.left_chrome_width()),
                cx,
            );
        }
        let panel_width = self.right_panel_width(window);
        let overlay_mode = self.effective_right_panel_mode(window) == RightPanelMode::Overlay;
        let panel_sample = motion::presence(
            "right-panel-layer",
            show_panel && overlay_mode,
            if !reset && overlay_mode && !cx.has_active_drag() && self.shell_drag.is_none() {
                cx.theme().motion_tokens().duration_normal
            } else {
                Duration::ZERO
            },
            window,
            cx,
        );
        let overlay_panel = panel_sample.should_render();
        self.set_overlay_open("plugin-right-panel", overlay_panel, cx);
        let docked_target = if show_panel && !overlay_mode {
            panel_width
        } else {
            px(0.)
        };
        let docked_width = gpui_kit::base::motion::spring(
            "right-panel-docked-width",
            docked_target,
            if reset
                || showing_web
                || overlay_mode
                || cx.has_active_drag()
                || self.shell_drag.is_some()
            {
                gpui_kit::base::motion::Spring::new(Duration::ZERO)
            } else {
                cx.theme().motion_tokens().spring_move
            },
            window,
            cx,
        )
        .clamp(px(0.), panel_width);
        if !show_panel && !overlay_panel && docked_width <= px(0.1) {
            self.plugins.exiting_panel = None;
        }
        let panel_share =
            docked_width + px(GAP) * (f32::from(docked_width) / f32::from(panel_width));
        let card_docked = self.plugins.right.popover.is_some()
            && Self::popover_can_dock(window, self.left_chrome_width());
        let viewport = window.viewport_size();
        let fused_panel = self.fused_panel();
        let mut target = motion::Geometry {
            outside: panel_share,
            radius: if fused_panel { 16. } else { 19. },
            ..Default::default()
        };
        if show_panel {
            let top = if overlay_mode { px(0.) } else { px(ISLAND_TOP) };
            target.bounds = Bounds::new(
                point(viewport.width - panel_width - px(GAP), top),
                size(panel_width, viewport.height - top - px(GAP)),
            );
        } else if self.promoted_modal.is_some() {
            target.bounds = motion::full_modal_bounds(viewport);
            target.radius = palette::RADIUS_DIALOG.into();
        } else if self.plugins.right.popover.is_some() {
            let width = self.card_width(window);
            let inset = px(2. * GAP + 1.);
            let top = px(MAIN_HEADER_BOTTOM + GAP);
            let height = self.surface_morph.card_height.get();
            target.bounds = Bounds::new(
                point(viewport.width - width - inset, top),
                size(
                    width,
                    if height > px(0.) {
                        height
                    } else {
                        viewport.height - top - inset
                    },
                ),
            );
            target.radius = 16.;
            if card_docked {
                target.inside = width + px(2. * GAP);
            }
        }
        let tab_target = tracking_tab
            && self.promoted_modal.is_none()
            && self.plugins.tabs(&self.view).active.is_some()
            && !show_panel;
        if tab_target {
            // 标签页实际占据主岛描边内、标签栏下的正文矩形。不能插值到默认的零矩形。
            let left = self.left_chrome_width() - px(GAP - 1.);
            let top = px(MAIN_HEADER_BOTTOM);
            target.bounds = Bounds::new(
                point(left, top),
                size(
                    (viewport.width - left - px(GAP + 1.)).max(px(0.)),
                    (viewport.height - top - px(GAP + 1.)).max(px(0.)),
                ),
            );
            target.radius = 0.;
        }
        if overlay_panel {
            target.header_inset = panel_width + px(2. * GAP);
        }
        self.surface_morph.sample(target);
        // 同屏恢复的持久右栏及其手柄使用自己的目标尺寸，只有正文占位随升格过渡。
        if tracking_tab && show_panel {
            self.surface_morph.geometry.bounds = target.bounds;
        }
        let morphing = self.surface_morph.active();
        let geometry = self.surface_morph.geometry;
        let shell = geometry.bounds;
        let visual_width = if morphing && show_panel {
            shell.size.width
        } else {
            panel_width
        };
        let layout = chat::timeline::ReadingLayout {
            sides_closed: self.sidebar_extent() == 0.
                && !show_panel
                && self.plugins.right.popover.is_none(),
            resizing: self.shell_drag.is_some() || morphing,
        };
        // 每次构建时写入再移除会让 GPUI 判定根视图读过的布局已变化。
        if cx
            .try_global::<chat::timeline::ReadingLayout>()
            .is_none_or(|old| {
                old.sides_closed != layout.sides_closed || old.resizing != layout.resizing
            })
        {
            cx.set_global(layout);
        }
        self.sync_plugin_visibility(show_panel);
        // 右栏退场动画可能和标签页同帧显示，此时优先把共享编辑器交给标签页。
        let mut command_tab =
            self.plugins.tabs(&self.view).active.clone().map(|id| {
                self.plugin_surface(&id, tether_plugins::PluginSlot::CommandTab, window, cx)
            });
        let palette = Palette::current(cx);
        // 只挂载一份目标内容。用外壳裁剪目标尺寸，避免从窄卡片宽度逐帧重排编辑器。
        let tab_layer = if tab_target && morphing {
            command_tab.take().map(|tab| {
                let mut body = v_flex()
                    .flex_shrink_0()
                    .when_else(
                        showing_web,
                        |body| body.size_full(),
                        |body| {
                            body.w(target.bounds.size.width)
                                .h(target.bounds.size.height)
                        },
                    )
                    .child(tab);
                if !showing_web {
                    body = body.opacity(self.surface_morph.content_opacity());
                }
                v_flex()
                    .absolute()
                    .debug_selector(|| "surface-tab-shell".into())
                    .left(shell.left())
                    .top(shell.top())
                    .w(shell.size.width)
                    .h(shell.size.height)
                    .overflow_hidden()
                    .rounded(px(geometry.radius))
                    .bg(palette.island_bg)
                    .occlude()
                    .child(body)
                    .child(self.surface_morph.record(0.))
            })
        } else {
            None
        };
        let lift = self.morph_offset(tether_plugins::SurfaceMode::Panel, window, cx);
        let panel = (show_panel
            || (self.plugins.exiting_panel.is_some() && (overlay_panel || docked_width > px(0.1))))
        .then(|| {
            let panel = self
                .plugin_panel(overlay_panel, window, cx)
                .w(visual_width)
                .when(!tracking_tab, |panel| {
                    panel.child(self.surface_morph.record(1.))
                })
                .overflow_hidden()
                .h_full()
                .bg(if fused_panel {
                    palette.tray_bg
                } else {
                    palette.island_bg
                });
            let edge = show_panel.then(|| self.panel_edge(window, cx)).flatten();
            h_flex()
                .relative()
                .items_stretch()
                .flex_shrink_0()
                .pl(px(GAP))
                .w(visual_width + px(GAP))
                .child(raised(
                    panel,
                    palette,
                    geometry.radius,
                    palette::Elevation::Raised,
                ))
                .on_mouse_down(MouseButton::Left, |event, w, _| {
                    if event.position.y < px(TOP_INSET + CHROME_TOP) {
                        w.prevent_default();
                    }
                })
                .children(edge)
        });
        let popover = self.plugin_popover(false, window, cx);
        let system_popover = self
            .plugin_popover(true, window, cx)
            .map(|(_, card)| deferred(card).with_priority(3));
        let mut tools = None;
        let header = match &self.view {
            View::Command => {
                tools = Some(self.command_tools(cx));
                Some(
                    browser_header(palette)
                        .debug_selector(|| "command-tabs".into())
                        .child(self.session_tab(window, cx)),
                )
            }
            View::Plugin(id) => self.plugin_main_header(&id.clone(), &mut tools, window, cx),
            _ => None,
        };
        let header_inset = overlay_panel && header.is_some();
        let header = header.map(|h| {
            h.when(geometry.header_inset > px(0.), |el| {
                el.pr(geometry.header_inset)
            })
        });
        let popover_margin_top = px(if header.is_some() {
            GAP
        } else {
            CHROME_TOP + GAP
        });
        let (docked_popover, overlay_popover) = match popover {
            Some((_, card)) if morphing => (
                None,
                Some(
                    deferred(
                        card.absolute()
                            .top(shell.top())
                            .right(viewport.width - shell.right())
                            .w(shell.size.width)
                            .h(shell.size.height)
                            .max_h(shell.size.height)
                            .rounded(px(geometry.radius))
                            .occlude(),
                    )
                    .with_priority(2),
                ),
            ),
            Some((true, card)) => (
                Some(card.mt(popover_margin_top).mx(px(GAP)).mb(px(GAP))),
                None,
            ),
            Some((false, card)) => (None, Some(deferred(card).with_priority(2))),
            None => (None, None),
        };
        let (docked_panel, overlay_panel) = match panel {
            Some(panel) if morphing && !overlay_panel => (
                None,
                Some(deferred(
                    panel
                        .absolute()
                        .top(shell.top())
                        .right(viewport.width - shell.right())
                        .h(shell.size.height)
                        .occlude(),
                )),
            ),
            Some(panel) if overlay_panel => {
                let viewport = Bounds::new(Point::default(), window.viewport_size());
                let dismiss =
                    move |view: &mut Self, position: Point<Pixels>, cx: &mut Context<Self>| {
                        if viewport.contains(&position)
                            && position.x < viewport.right() - panel_width - px(2. * GAP)
                            && view.shell_drag.is_none()
                            && !view.open_overlays.contains("plugin-modal")
                            && !view.open_overlays.contains("plugin-popover")
                            && !view.open_overlays.contains("plugin-system-popover")
                            && !view.right_panel_menu_open()
                            && !view
                                .plugins
                                .right_panel_triggers
                                .borrow()
                                .iter()
                                .any(|bounds| bounds.contains(&position))
                        {
                            view.dismiss_visible_panel(cx);
                        }
                    };
                (
                    None,
                    Some(deferred(
                        // 面板已经使用 Raised 阴影，过渡只改变透明度和位置。
                        panel
                            .opacity(panel_sample.progress)
                            .absolute()
                            .top_0()
                            .bottom(px(GAP + lift))
                            .right(px(GAP) - panel_width * (1. - panel_sample.progress))
                            .when(morphing, |el| {
                                el.top(shell.top())
                                    .bottom(viewport.size.height - shell.bottom())
                                    .right(viewport.size.width - shell.right())
                            })
                            .occlude()
                            .on_mouse_down_out(cx.listener(
                                move |view, event: &MouseDownEvent, _, cx| {
                                    // 顶栏控件在点击完成前保持原位。
                                    if !header_inset
                                        || event.button != MouseButton::Left
                                        || (view.view != View::Command
                                            && event.position.y >= px(MAIN_HEADER_BOTTOM))
                                    {
                                        dismiss(view, event.position, cx);
                                    }
                                },
                            ))
                            .when(header_inset && show_panel, |panel| {
                                panel.on_mouse_up_out(
                                    MouseButton::Left,
                                    cx.listener(move |view, event: &MouseUpEvent, _, cx| {
                                        if view.view == View::Command
                                            || event.position.y < px(MAIN_HEADER_BOTTOM)
                                        {
                                            dismiss(view, event.position, cx);
                                        }
                                    }),
                                )
                            })
                            .when(!show_panel, |panel| {
                                panel.child(div().absolute().inset_0().occlude())
                            }),
                    )),
                )
            }
            panel => (
                panel.map(|panel| {
                    div()
                        .flex_shrink_0()
                        .w(panel_share)
                        .mb(px(lift))
                        .when(docked_width < panel_width, |el| el.overflow_hidden())
                        .child(panel.h_full())
                }),
                None,
            ),
        };
        let rail = self.rail(window, cx);
        let sidebar_target = self.sidebar_extent();
        let sidebar_extent = gpui_kit::base::motion::spring(
            SharedString::from(format!("sidebar-width:{:?}", self.view)),
            px(sidebar_target),
            if showing_web || self.shell_drag.is_some() || cx.reduce_motion() {
                gpui_kit::base::motion::Spring::new(Duration::ZERO)
            } else {
                cx.theme().motion_tokens().spring_move
            },
            window,
            cx,
        )
        .max(px(0.));
        let sessions = match &self.view {
            _ if sidebar_extent <= px(0.1) => None,
            _ if self.show_sessions_in_sidebar => {
                Some(self.session_list(window, cx).into_any_element())
            }
            View::BotWeb
                if self.state.active().is_some() && self.bridge.web_bots().next().is_none() =>
            {
                Some(self.session_list(window, cx).into_any_element())
            }
            View::BotWeb => Some(
                v_flex()
                    .size_full()
                    .justify_center()
                    .items_center()
                    .gap_2()
                    .debug_selector(|| "bot-sidebar-placeholder".into())
                    .text_color(palette.text_secondary)
                    .child(Icon::new(AppIcon::Blocks).size(px(20.)))
                    .child(Label::new("预留扩展区（待规划）").text_xs().truncate())
                    .into_any_element(),
            ),
            View::Settings => Some(self.settings_sidebar(window, cx).into_any_element()),
            View::Plugin(id) => match self.plugins.sidebar_mode(id) {
                tether_plugins::SidebarMode::None => None,
                tether_plugins::SidebarMode::Plugin => Some(
                    self.plugin_surface(
                        &id.clone(),
                        tether_plugins::PluginSlot::LeftSidebar,
                        window,
                        cx,
                    )
                    .into_any_element(),
                ),
                tether_plugins::SidebarMode::Sessions => {
                    Some(self.session_list(window, cx).into_any_element())
                }
            },
            View::Command => Some(self.session_list(window, cx).into_any_element()),
            _ => None,
        };
        let sessions = sessions.map(|body| {
            let width = (sidebar_extent - px(GAP)).max(px(0.));
            let shrink = (f32::from(width) / 200.).min(1.);
            let card = raised(
                v_flex()
                    .debug_selector(|| "sidebar-island".into())
                    .min_h_0()
                    .w(width)
                    .my(px((1. - shrink) * 14.))
                    .opacity(shrink)
                    .overflow_hidden()
                    .bg(palette.sidebar_bg)
                    .child(body),
                palette,
                17.,
                palette::Elevation::Card,
            );
            h_flex()
                .items_stretch()
                .flex_shrink_0()
                .w(sidebar_extent)
                .child(card)
                .child(self.edge_handle(Edge::Sidebar, window, cx))
        });
        let has_composer = self.composer_id().is_some() && self.runtime.is_some();
        let modal = self.plugin_modal(window, cx);
        let (toast, overlay_toast) = if modal.is_some() || (!showing_web && overlay_panel.is_some())
        {
            // 弹窗和遮罩的优先级为 1，提示应在它们之上，仍低于模型选择器和确认框。
            let toast = self.toast_element(false, window, cx).map(|toast| {
                deferred(
                    div()
                        .absolute()
                        .right(px(21.))
                        .bottom_6()
                        .occlude()
                        .child(toast),
                )
                .with_priority(if modal.is_some() { 3 } else { 1 })
            });
            (None, toast)
        } else if showing_web {
            (None, None)
        } else {
            (
                (!has_composer)
                    .then(|| self.toast_element(false, window, cx))
                    .flatten(),
                None,
            )
        };
        let dialog = self
            .plugin_dialog(window, cx)
            .map(|dialog| deferred(dialog).with_priority(5));
        let body = match self.view {
            View::Command | View::Plugin(_) if tab_layer.is_some() => {
                // 过渡中保留原工作面的背景，禁止其接收输入；目标标签仅在上层挂载一次。
                let origin = self
                    .plugins
                    .tabs(&self.view)
                    .items
                    .iter()
                    .find(|tab| {
                        Some(&tab.plugin_id) == self.plugins.tabs(&self.view).active.as_ref()
                    })
                    .and_then(|tab| tab.return_view.as_ref());
                let previous = if let View::Plugin(id) = &self.view {
                    self.plugins.main_preview(id, cx)
                } else if let Some(View::Plugin(id)) = origin {
                    self.plugins.main_preview(id, cx)
                } else {
                    Some(self.conversation(window, cx).into_any_element())
                };
                v_flex()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .opacity(self.surface_morph.remaining())
                    .children(previous)
                    .child(div().absolute().inset_0().occlude())
                    .into_any_element()
            }
            View::Plugin(_) if command_tab.is_some() => {
                command_tab.take().unwrap().into_any_element()
            }
            View::Command => command_tab
                .unwrap_or_else(|| self.conversation(window, cx))
                .into_any_element(),
            #[cfg(target_os = "macos")]
            View::BotWeb => {
                let (bar, body) = self.bot_web_view(window, cx);
                tools = Some(bar);
                body.into_any_element()
            }
            #[cfg(not(target_os = "macos"))]
            View::BotWeb => Label::new("Bot 网页仅在 macOS 上可用")
                .px_6()
                .py_4()
                .into_any_element(),
            View::Plugin(ref id) => self
                .plugin_surface(
                    &id.clone(),
                    tether_plugins::PluginSlot::MainView,
                    window,
                    cx,
                )
                .into_any_element(),
            View::Plugins => {
                let status = self.plugin_status(cx);
                self.plugin_management(status, window, cx)
                    .into_any_element()
            }
            View::Settings => {
                let plugin_settings = self.plugin_settings(window, cx);
                self.settings(plugin_settings, window, cx)
                    .into_any_element()
            }
        };
        let view_key = match &self.view {
            View::Plugin(id) => SharedString::from(format!("view/plugin/{id}")),
            view => SharedString::from(format!("view/{}", view.key())),
        };
        let view_motion =
            window.use_keyed_state("main-view-motion", cx, |_, _| (view_key.clone(), false));
        if view_motion.read(cx).0 != view_key || reset && view_motion.read(cx).1 {
            view_motion.update(cx, |state, _| {
                *state = (view_key.clone(), !showing_web && !reset)
            });
        }
        let body = v_flex()
            .debug_selector(|| "main-body".into())
            .flex_1()
            .min_w_0()
            .h_full()
            .child(body)
            .when(
                tab_layer.is_none()
                    && self.plugins.tabs(&self.view).active.is_some()
                    && (!show_panel || tracking_tab)
                    && self.plugins.right.popover.is_none(),
                |body| body.child(self.surface_morph.record(0.)),
            );
        let body = if !showing_web && view_motion.read(cx).1 {
            motion::enter(
                body,
                view_key,
                Duration::from_millis(160),
                point(px(0.), px(6.)),
                false,
                cx,
            )
        } else {
            body.into_any_element()
        };

        if self
            .model_picker
            .as_ref()
            .is_some_and(|picker| !picker.rendered())
        {
            self.close_model_picker(window, cx, true);
        }
        let root = v_flex();
        #[cfg(target_os = "macos")]
        let handles = self.web_drag_handles.clone();
        #[cfg(target_os = "macos")]
        let root = root.capture_any_mouse_down(move |event, window, _| {
            // AppKit 仍会把拖动和松手交给按下手柄的 GPUI 视图，无需让网页失焦。
            if event.button == MouseButton::Left
                && handles.borrow().iter().any(|b| b.contains(&event.position))
            {
                return;
            }
            if let Some(view) = crate::webview::gpui_native_view(window) {
                crate::webview::capture_gpui_click(&view, event.position);
            }
        });
        let root = root
            .child({
                let moved = cx.listener(|view, event: &MouseMoveEvent, _, cx| {
                    if event.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    if let Some(drag) = view.shell_drag.as_mut() {
                        let before = (drag.visual(), drag.armed());
                        drag.update(event.position);
                        cx.stop_propagation();
                        if before != (drag.visual(), drag.armed()) {
                            cx.notify();
                        }
                    }
                });
                let released = cx.listener(|view, event: &MouseUpEvent, window, cx| {
                    view.finish_shell_drag(event, window, cx)
                });
                canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        window.on_mouse_event(move |event, phase, window, cx| {
                            if phase.capture() {
                                moved(event, window, cx);
                            }
                        });
                        window.on_mouse_event(move |event, phase, window, cx| {
                            if phase.capture() {
                                released(event, window, cx);
                            }
                        });
                    },
                )
                .absolute()
                .inset_0()
            })
            .capture_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && (view.finish_plugin_dialog(false, window, cx)
                        || (view
                            .workspace_group_name
                            .read(cx)
                            .focus_handle(cx)
                            .is_focused(window)
                            && view.cancel_workspace_group_edit(window, cx)))
                {
                    cx.stop_propagation();
                }
            }))
            .items_stretch()
            .size_full()
            .overflow_hidden()
            .bg(palette.canvas_bg)
            .text_color(palette.text_primary)
            .text_size(px(14.));
        #[cfg(target_os = "macos")]
        let root = root.child({
            let host = self.embed_webviews.clone();
            let overlay_open = self.shell_drag.is_some()
                || (self.view == View::Command && self.slash_composer.is_open())
                || !self.open_overlays.is_empty()
                || self.open_session_menu.is_some()
                || self.open_workspace_menu.is_some()
                || self.open_workspace_group_menu.is_some();
            canvas(
                |_, _, _| (),
                move |_, (), _, _| host.borrow_mut().begin_frame(overlay_open),
            )
            .absolute()
        });
        let main = raised(
            v_flex()
                .debug_selector(|| "main-island".into())
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .bg(palette.island_bg)
                .children(header)
                .child(
                    h_flex()
                        .items_start()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(body)
                        .children(docked_popover)
                        .when(morphing, |row| {
                            row.child(div().flex_shrink_0().w(geometry.inside))
                        }),
                )
                .children(
                    toast.map(|toast| div().absolute().right(px(21.)).bottom_6().child(toast)),
                ),
            palette,
            19.,
            palette::Elevation::Card,
        );
        let hint = self
            .shell_drag
            .as_ref()
            .filter(|drag| drag.armed())
            .map(|drag| {
                let label = match &drag.edge {
                    Edge::Sidebar => "松手收起侧栏",
                    Edge::Card {
                        plugin,
                        tab: Some(entry),
                        ..
                    }
                    | Edge::Panel {
                        plugin,
                        tab: Some(entry),
                        ..
                    } if self.inspector_expands_in_modal(plugin)
                        || self.entry_expands_in_modal(plugin, entry) =>
                    {
                        "松手在当前视图全屏查看"
                    }
                    Edge::Morph {
                        plugin,
                        entry,
                        to: tether_plugins::SurfaceMode::Tab,
                        ..
                    } => {
                        if self.entry_expands_in_modal(plugin, entry) {
                            "松手在当前视图全屏查看"
                        } else {
                            "松手移至标签栏"
                        }
                    }
                    Edge::Card { .. } | Edge::Panel { .. } => "松手移至标签栏",
                    Edge::Morph {
                        from: tether_plugins::SurfaceMode::Card,
                        ..
                    } => "松手展开为右侧区块",
                    Edge::Morph { .. } => "松手收折为小卡片",
                };
                deferred(
                    h_flex()
                        .absolute()
                        .top(px(ISLAND_TOP + 6.))
                        .left_0()
                        .right(if showing_web && show_panel && drag.edge != Edge::Sidebar {
                            panel_width + px(GAP)
                        } else {
                            px(0.)
                        })
                        .justify_center()
                        .child(
                            div()
                                .debug_selector(|| "edge-hint".into())
                                .rounded_full()
                                .px_3()
                                .py_1()
                                .bg(palette.accent)
                                .text_color(palette.accent_foreground)
                                .text_sm()
                                .child(label),
                        ),
                )
                .with_priority(4)
            });
        let root = root
            .relative()
            .child(self.chrome(tools).when(
                geometry.header_inset > px(0.) && (show_panel || morphing),
                |bar| bar.mr(geometry.header_inset),
            ))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .m(px(GAP))
                    .child(rail.mr(px(GAP)))
                    .children(sessions)
                    .child(main)
                    .children(docked_panel)
                    .when(morphing, |row| {
                        row.child(div().flex_shrink_0().w(geometry.outside))
                    }),
            )
            .children(tab_layer)
            .children(hint)
            .children(overlay_panel)
            .children(overlay_toast)
            .children(overlay_popover)
            .children(system_popover)
            .children(modal)
            .children(dialog);
        #[cfg(target_os = "macos")]
        let root = root.child({
            let host = self.embed_webviews.clone();
            canvas(
                |_, _, _| (),
                move |_, (), window, _| host.borrow_mut().end_frame(window, palette),
            )
            .absolute()
        });
        root.child({
            let cache = self.thumbnails.clone();
            // 即使本帧没有会话视图，也要结算上一帧的可见缩略图。
            canvas(
                |_, _, _| (),
                move |_, (), window, cx| {
                    let evicted = cache.borrow_mut().finish_frame();
                    if !evicted.is_empty() {
                        window.defer(cx, move |window, _| {
                            for image in evicted {
                                image.drop_from_window(window);
                            }
                        });
                    }
                },
            )
            .absolute()
        })
    }
}

// 插件已在桥接线程逐条收到原始事件。这里只合并桌面刷新，保留事件边界和顺序。
async fn desktop_batch(
    first: RuntimeEvent,
    receive: &Receiver<RuntimeEvent>,
    executor: &BackgroundExecutor,
) -> Vec<RuntimeEvent> {
    let is_delta = |event: &RuntimeEvent| {
        matches!(event,
            RuntimeEvent::SessionEventAppended(event) if matches!(event.kind,
                SessionEventKind::AssistantDelta { .. } | SessionEventKind::ThoughtDelta { .. })
        )
    };
    let mut batch = vec![first];
    if !is_delta(&batch[0]) {
        return batch;
    }
    let mut deadline = executor.timer(Duration::from_millis(20));
    loop {
        tokio::select! {
            biased;
            _ = &mut deadline => break,
            next = receive.recv() => {
                let Ok(event) = next else { break };
                let flush = !is_delta(&event);
                batch.push(event);
                if flush { break; }
            }
        }
    }
    batch
}

pub(crate) fn bridge_runtime_events(
    subscription: mpsc::Receiver<RuntimeEvent>,
    relay: impl Fn(&RuntimeEvent) + Send + 'static,
) -> io::Result<Receiver<RuntimeEvent>> {
    let (send, receive) = unbounded();
    thread::Builder::new()
        .name("tether-ui-events".into())
        .spawn(move || {
            for event in subscription {
                relay(&event);
                if send.send_blocking(event).is_err() {
                    break;
                }
            }
        })?;
    Ok(receive)
}

fn details() -> Stateful<Div> {
    v_flex()
        .id("details")
        .flex_1()
        .min_h_0()
        .px_6()
        .pt(px(72.))
        .pb_7()
        .overflow_y_scroll()
}

fn settings_card(palette: Palette) -> Div {
    raised(
        v_flex().min_w_0().gap_4().p_5().bg(palette.surface_bg),
        palette,
        RADIUS_CARD.into(),
        palette::Elevation::Card,
    )
}

fn icon_button(id: impl Into<ElementId>, icon: AppIcon, label: &'static str) -> Button {
    Button::new(id)
        .ghost()
        .size(px(28.))
        .p_0()
        .child(Icon::new(icon).size(px(15.)))
        .tooltip(label)
        .accessibility_label(label)
}

fn pill(label: impl Into<SharedString>, cx: &App) -> Div {
    let palette = Palette::current(cx);
    h_flex()
        .min_w_0()
        .h(px(22.))
        .px_2()
        .rounded(RADIUS_CONTROL)
        .bg(palette.soft_bg)
        .text_size(px(11.))
        .line_height(px(18.))
        .child(
            Label::new(label)
                .truncate()
                .text_color(palette.text_secondary),
        )
}

fn status_dot(color: Hsla) -> Div {
    div().size(px(6.)).flex_shrink_0().rounded_full().bg(color)
}
