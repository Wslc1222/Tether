mod charts;
mod composer;
mod images;
mod management;
mod message;
mod rpc;
mod settings;
mod style;
mod surfaces;
mod tab_strip;
mod timeline;
pub(super) use surfaces::{append_plugin_menu, plugin_icon};

#[cfg(test)]
mod tests;

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{btree_map::Entry, BTreeMap, HashMap, HashSet, VecDeque},
    io,
    ops::Range,
    rc::Rc,
    sync::Arc,
};

use crate::attachments::DraftImage;
use gpui_kit::{
    base::{self, h_flex, v_flex, LogicalStyledExt, SelectableText, StyledExt, TestTextExt},
    component::{
        alert::Alert,
        avatar::Avatar,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        input::{
            Enter, Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp, Paste,
            Textarea, TextareaState,
        },
        label::Label,
        menu::{DropdownMenu, PopupMenuItem},
        progress::{Progress, ProgressCircle},
        switch::Switch,
        tab::{Tab, TabBar},
        tooltip::Tooltip,
        ActiveTheme, Disableable, Icon, IconName, Sizable, Size,
    },
    prelude::FluentBuilder as _,
    *,
};
use serde_json::{json, Value};
use tether_plugins::{
    ui::{AvatarShape, AvatarSize, CompletionTrigger, ProgressVariant, UiEntrance},
    MainLayout, ModalSize, PluginDiscoveryIssue, PluginSlot, PluginSnapshot, PluginState,
    SelectOption, SessionNotificationEvent, TabItem, UiNode,
};

use crate::{
    attachments::{self, AttachmentSource},
    icons::AppIcon,
    notifications::{NotificationPayload, NotificationTarget, PluginNotification},
    plugin_worker::{PluginCatalog, PluginOperation, PluginStartup, PluginWorker},
    state::ConsoleState,
};

use super::{
    diff_editor::{DiffAction, DiffView},
    icon_button,
    markdown::FileSource,
    markdown::RenderCache,
    model_picker::{ModelPicker, PickerState},
    motion,
    new_session::DraftOptions,
    palette::{tabular_numbers, Palette, RADIUS_CARD, RADIUS_CONTROL, RADIUS_DIALOG, RADIUS_MICRO},
    pill,
    toast::ToastKind,
    TetherWindow, View, CHROME_TOP, PLUGIN_PANEL_WIDTH,
};

pub(super) type OverlayTriggers = Rc<RefCell<Vec<Bounds<Pixels>>>>;
const PLUGIN_COMPLETION_CONTEXT: &str = "TetherPluginTextarea";
const MAX_PENDING_TEXTAREA_ECHOES: usize = 32;

#[derive(Default)]
pub(super) struct PluginsState {
    pub(super) worker: Option<PluginWorker>,
    #[cfg(target_os = "macos")]
    mounted_web: Option<WebNavigation>,
    #[cfg(target_os = "macos")]
    flushing: bool,
    #[cfg(target_os = "macos")]
    flush_reply: Option<tokio::sync::oneshot::Sender<Result<Value, tether_plugins::RpcError>>>,
    discovery: Option<tokio::sync::watch::Receiver<PluginCatalog>>,
    cards: BTreeMap<String, PluginCard>,
    install_root: Option<std::path::PathBuf>,
    pub(super) right: RightSurfaceState,
    visible_entries: Vec<SurfaceSelection>,
    system_triggers: OverlayTriggers,
    card_widths: HashMap<String, Pixels>,
    pub(super) panel_widths: HashMap<String, Pixels>,
    tabs_by_view: HashMap<View, ViewTabs>,
    pub(super) exiting_panel: Option<String>,
    pub(super) right_panel_triggers: OverlayTriggers,
    visible: std::collections::BTreeSet<(String, PluginSlot)>,
    pub(super) dialog: Option<rpc::Dialog>,
    exiting_dialog: Option<rpc::Dialog>,
    modal: Option<PluginModal>,
    exiting_modal: Option<PluginModal>,
    issues: Arc<[PluginDiscoveryIssue]>,
    scan: u64,
    revision: u64,
    pub(super) error: Option<SharedString>,
    pending: Option<PluginOperation>,

    pub(super) popover_triggers: OverlayTriggers,
}

#[cfg(target_os = "macos")]
#[derive(Clone)]
struct WebNavigation {
    view: View,
    right: RightSurfaceState,
    panel_open: bool,
    tabs: HashMap<View, ViewTabs>,
    sessions: bool,
}

#[cfg(target_os = "macos")]
impl WebNavigation {
    fn capture(window: &TetherWindow) -> Self {
        Self {
            view: window.view.clone(),
            right: window.plugins.right.clone(),
            panel_open: window.plugin_panel_open,
            tabs: window.plugins.tabs_by_view.clone(),
            sessions: window.show_sessions_in_sidebar,
        }
    }

    fn matches(&self, window: &TetherWindow) -> bool {
        self.view == window.view
            && self.panel_open == window.plugin_panel_open
            && self.sessions == window.show_sessions_in_sidebar
            && self.right == window.plugins.right
            && self.tabs == window.plugins.tabs_by_view
    }

    fn restore(self, window: &mut TetherWindow, cx: &mut Context<TetherWindow>) {
        window.view = self.view;
        window.plugin_panel_open = self.panel_open;
        window.plugins.right = self.right;
        window.plugins.tabs_by_view = self.tabs;
        window.plugins.exiting_panel = None;
        window.show_sessions_in_sidebar = self.sessions;
        window.set_overlay_open(
            "plugin-system-popover",
            window.plugins.right.system_popover.is_some(),
            cx,
        );
        window.set_overlay_open(
            "plugin-popover",
            window
                .plugins
                .right
                .popover
                .as_ref()
                .is_some_and(|p| !p.docked),
            cx,
        );
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct RightSurfaceState {
    views: HashMap<View, ViewRightSurface>,
    pub(super) inspector: Option<InspectorState>,
    pub(super) system_popover: Option<PluginPopoverState>,
    pub(super) popover: Option<PluginPopoverState>,
    pub(super) panel_plugin: Option<String>,
    was_dockable: Option<bool>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct InspectorState {
    plugin_id: String,
    entry_id: Option<String>,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct ViewRightSurface {
    active: Option<SurfaceSelection>,
    preferred_mode: tether_plugins::SurfaceMode,
    last_entry: Option<(String, String)>,
    auto_open_suppressed: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct SurfaceSelection {
    plugin_id: String,
    entry_id: Option<String>,
    mode: tether_plugins::SurfaceMode,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct ViewTabs {
    pub(super) items: Vec<CommandTab>,
    pub(super) active: Option<String>,
    pub(super) entries: HashMap<String, String>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct CommandTab {
    pub(super) return_view: Option<View>,
    pub(super) plugin_id: String,
    pub(super) title: String,
    pub(super) icon: Option<AppIcon>,
    pub(super) badge: Option<String>,
    pub(super) badge_tone: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct PluginPopoverState {
    pub(super) plugin_id: String,
    action_id: String,
    pub(super) docked: bool,
}

struct PluginModal {
    plugin_id: String,
    title: String,
    size: ModalSize,
    restart_count: u64,
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Surface {
    Slot(PluginSlot),
    Block(u64),
}

impl Surface {
    fn clickable(self, element: Stateful<Div>) -> Stateful<Div> {
        element.when(
            matches!(
                self,
                Self::Slot(PluginSlot::MainHeader | PluginSlot::HeaderTools)
            ),
            |el| el.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
        )
    }

    fn origin(self) -> (&'static str, Option<PluginSlot>) {
        match self {
            Self::Slot(slot) => ("slot", Some(slot)),
            Self::Block(_) => ("rich_block", None),
        }
    }
}

struct PluginDragPayload {
    plugin_id: String,
    slot: PluginSlot,
    drag_type: String,
    payload: Value,
    preview_label: Option<String>,
}

struct PluginDragPreview(Option<String>);

impl Render for PluginDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        h_flex()
            .gap_2()
            .max_w(px(220.))
            .px_2()
            .py_1()
            .rounded(RADIUS_CARD)
            .bg(palette.surface_bg.opacity(0.92))
            .shadow_md()
            .child(
                Icon::new(AppIcon::GripVertical)
                    .size(px(14.))
                    .text_color(palette.text_secondary),
            )
            .children(self.0.clone().map(|label| {
                Label::new(label)
                    .text_sm()
                    .text_color(palette.text_body)
                    .min_w_0()
                    .truncate()
            }))
    }
}

const PLUGIN_BLOCK_CACHE_CAPACITY: usize = 256;
const RETAINED_WIDGETS_PER_KIND: usize = 128;
const RETAINED_EDITORS: usize = 12;
const PLUGIN_BLOCK_BYTES: usize = 16 << 20;

struct PluginBlock {
    language: String,
    source: String,
    output: OnceCell<tether_plugins::RichBlockOutput>,
}

impl PluginBlock {
    fn bytes(&self) -> usize {
        let mut bytes = size_of::<Self>() + self.language.capacity() + self.source.capacity();
        if let Some(output) = self.output.get() {
            // 只在插件返回时计费一次，流式计数避免再分配整棵树的 JSON 副本。
            struct Counter(usize);
            impl io::Write for Counter {
                fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                    self.0 += buf.len();
                    Ok(buf.len())
                }
                fn flush(&mut self) -> io::Result<()> {
                    Ok(())
                }
            }
            let mut count = Counter(0);
            if serde_json::to_writer(&mut count, output).is_err() {
                return usize::MAX;
            }
            bytes += count.0;
            output.node.visit(&mut |_| bytes += size_of::<UiNode>());
        }
        bytes
    }
}

struct PluginCard {
    blocks: RenderCache<u64, Rc<PluginBlock>>,
    startup_enabled: bool,
    snapshot: Arc<PluginSnapshot>,
    widgets: BTreeMap<Surface, PluginWidgets>,
    shared_diffs: SharedDiffs,
    panel_scroll: ScrollHandle,
    logs_open: bool,
    logs_visible: Cell<bool>,
    settings: settings::PluginSettingsForm,
}

struct PluginDiff {
    path: String,
    revision: Option<u64>,
    baseline: Option<String>,
    dirty_while_hidden: Cell<bool>,
    editor: Entity<DiffView>,
    surface: Rc<Cell<Surface>>,
    _subscription: Subscription,
}

impl PluginDiff {
    fn has_edits(&self, cx: &App) -> bool {
        // value() 会把 Rope 展平。离屏的脏编辑器再次挂载前无需反复复制全文。
        if self.dirty_while_hidden.get() {
            return true;
        }
        let dirty = self
            .baseline
            .as_ref()
            .is_some_and(|saved| self.editor.read(cx).value(cx).as_ref() != saved);
        self.dirty_while_hidden.set(dirty);
        dirty
    }
}

impl PluginInput {
    fn has_edits(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        state.is_composing() || state.text() != &self.declared
    }
}

impl PluginTextarea {
    fn has_draft(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        !self.attachments.is_empty()
            || state.is_composing()
            || state.text().len() != 0
            || !self.declared.is_empty()
            || !self.pending_echoes.is_empty()
    }
}

impl PluginWidgets {
    fn prune_editors(&mut self, cx: &App) {
        if self.diffs.len() > RETAINED_EDITORS {
            self.diffs
                .retain(|key, diff| self.rendered_widgets.contains(key) || diff.has_edits(cx));
        }
        if self.textareas.len() > RETAINED_EDITORS {
            self.textareas
                .retain(|key, field| self.rendered_widgets.contains(key) || field.has_draft(cx));
        }
    }

    fn has_edits(&self, cx: &App) -> bool {
        !self.questions.is_empty()
            || self.inputs.values().any(|input| input.has_edits(cx))
            || self.textareas.values().any(|field| field.has_draft(cx))
            || self.diffs.values().any(|diff| diff.has_edits(cx))
    }
}

#[derive(Default)]
struct SharedDiffs {
    editors: HashMap<SharedString, PluginDiff>,
    mounted: HashSet<SharedString>,
}

#[derive(Default)]
struct PluginWidgets {
    block: std::rc::Weak<PluginBlock>,
    outer_scroll: ScrollHandle,
    inputs: HashMap<SharedString, PluginInput>,
    rendered_inputs: HashMap<SharedString, PluginInputKind>,
    tabs: HashMap<SharedString, String>,
    expanded: HashMap<SharedString, bool>,
    scrolls: HashMap<SharedString, crate::ui::chat::timeline::ChatViewport>,
    panel_scrolls: HashMap<SharedString, ScrollHandle>,
    timeline_views: HashMap<SharedString, timeline::TimelineCache>,
    textareas: HashMap<SharedString, PluginTextarea>,
    diffs: HashMap<SharedString, PluginDiff>,
    questions: HashMap<(String, String), composer::PluginQuestion>,
    inline_diffs: Rc<RefCell<crate::ui::chat::blocks::DiffCache>>,
    message_disclosures: HashMap<SharedString, Rc<RefCell<HashSet<String>>>>,
    selects: HashMap<SharedString, SelectChoice>,
    model_pickers: HashMap<SharedString, PluginModelPicker>,
    switches: HashMap<SharedString, (String, bool, bool)>,
    checkboxes: HashMap<SharedString, (String, bool, bool)>,
    rendered_widgets: HashSet<SharedString>,
}

#[derive(IntoElement)]
struct PluginSpinner {
    size: Size,
    color: Option<Hsla>,
}

impl RenderOnce for PluginSpinner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let icon = move || {
            Icon::new(IconName::Loader)
                .with_size(self.size)
                .when_some(self.color, |icon, color| icon.text_color(color))
        };
        if cx.reduce_motion() {
            icon().into_any_element()
        } else {
            motion::looping(
                "spinner",
                std::time::Duration::from_millis(800),
                move |phase| {
                    icon()
                        .transform(Transformation::rotate(percentage(phase)))
                        .into_any_element()
                },
            )
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PluginInputKind {
    Input,
    Textarea,
}

struct PluginTextarea {
    rows: usize,
    max_rows: usize,
    placeholder: String,
    action: String,
    declared: String,
    revision: Option<u64>,
    pending_echoes: VecDeque<SharedString>,
    submit_on_enter: bool,
    emit_on_change: bool,
    allow_images: bool,
    attachments: Vec<DraftImage>,
    submitted_images: Rc<[std::sync::Weak<tether_core::ManagedDraftFile>]>,
    state: Entity<TextareaState>,
    completions: Option<PluginTextareaCompletions>,
    _subscription: Subscription,
    _focus_observers: [Subscription; 2],
}

struct PluginTextareaCompletions {
    menu: Rc<RefCell<PluginCompletionMenu>>,
    _observer: Subscription,
}

#[derive(Default)]
struct PluginCompletionMenu {
    triggers: Vec<CompletionTrigger>,
    token: Option<PluginCompletionToken>,
    matches: Vec<usize>,
    dismissed: bool,
    selected: usize,
    scroll: ScrollHandle,
}

#[derive(PartialEq, Eq)]
struct PluginCompletionToken {
    range: Range<usize>,
    trigger: usize,
    query: String,
}

#[derive(Clone, Copy)]
enum PluginCompletionAction {
    MoveUp,
    MoveDown,
    Dismiss,
    Accept(Option<usize>),
}

impl PluginCompletionMenu {
    fn refresh(&mut self, editor: &Entity<TextareaState>, window: &mut Window, cx: &mut App) {
        let token = editor.update(cx, |input, cx| {
            if !input.focus_handle(cx).is_focused(window)
                || !input.selected_range().is_empty()
                || input.marked_text_range(window, cx).is_some()
            {
                return None;
            }
            let text = input.value();
            let cursor = input.cursor();
            let before = &text[..cursor];
            let start = before.rfind(char::is_whitespace).map_or(0, |offset| {
                offset + before[offset..].chars().next().unwrap().len_utf8()
            });
            let word = &before[start..];
            let (trigger, declaration) = self
                .triggers
                .iter()
                .enumerate()
                .filter(|(_, trigger)| {
                    !trigger.trigger.is_empty() && word.starts_with(&trigger.trigger)
                })
                .max_by_key(|(_, trigger)| trigger.trigger.len())?;
            let end = text[cursor..]
                .find(char::is_whitespace)
                .map_or(text.len(), |offset| cursor + offset);
            Some(PluginCompletionToken {
                range: start..end,
                trigger,
                query: word[declaration.trigger.len()..].to_owned(),
            })
        });
        if self.token == token {
            return;
        }
        self.token = token;
        self.dismissed = false;
        self.selected = 0;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.matches.clear();
        if let Some(token) = &self.token {
            let query = token.query.to_lowercase();
            let score = |field: &str| {
                let field = field.to_lowercase();
                if field == query {
                    Some(0)
                } else if field.starts_with(&query) {
                    Some(1)
                } else {
                    let mut letters = field.chars();
                    query
                        .chars()
                        .all(|ch| letters.any(|letter| letter == ch))
                        .then_some(2)
                }
            };
            let mut matches: Vec<_> = self.triggers[token.trigger]
                .items
                .iter()
                .enumerate()
                .filter_map(|(index, item)| {
                    if query.is_empty() {
                        return Some((0, index));
                    }
                    [
                        Some(item.value.as_str()),
                        Some(item.label.as_str()),
                        item.detail.as_deref(),
                    ]
                    .into_iter()
                    .flatten()
                    .filter_map(score)
                    .min()
                    .map(|score| (score, index))
                })
                .collect();
            matches.sort_unstable();
            self.matches
                .extend(matches.into_iter().map(|(_, index)| index));
        }
    }

    fn act(
        &mut self,
        action: PluginCompletionAction,
        editor: &Entity<TextareaState>,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        self.refresh(editor, window, cx);
        let Some(token) = self
            .token
            .as_ref()
            .filter(|_| !self.dismissed && !self.matches.is_empty())
        else {
            return false;
        };
        let count = self.matches.len();
        match action {
            PluginCompletionAction::Dismiss => self.dismissed = true,
            PluginCompletionAction::MoveDown | PluginCompletionAction::MoveUp => {
                let step = if matches!(action, PluginCompletionAction::MoveDown) {
                    1
                } else {
                    count - 1
                };
                self.selected = (self.selected + step) % count;
                self.scroll.scroll_to_item(self.selected);
            }
            PluginCompletionAction::Accept(index) => {
                let Some(index) = self.matches.get(index.unwrap_or(self.selected)) else {
                    return false;
                };
                let trigger = &self.triggers[token.trigger];
                let item = &trigger.items[*index];
                editor.update(cx, |input, cx| {
                    let text = input.value();
                    let start = text[..token.range.start].encode_utf16().count();
                    let len = text[token.range.clone()].encode_utf16().count();
                    let suffix = if token.range.end == text.len() {
                        " "
                    } else {
                        ""
                    };
                    input.replace_text_in_range(
                        Some(start..start + len),
                        &format!("{}{}{suffix}", trigger.trigger, item.value),
                        window,
                        cx,
                    );
                    input.focus(window, cx);
                });
                // 接受中间的词时，光标仍在触发词尾部，保持本次菜单关闭。
                self.refresh(editor, window, cx);
                self.dismissed = true;
            }
        }
        true
    }

    fn popup(
        &self,
        window: &Window,
        cx: &App,
        workspace: Option<&std::path::Path>,
        popover_triggers: Option<OverlayTriggers>,
        dispatch: impl Fn(PluginCompletionAction, &mut Window, &mut App) + Clone + 'static,
    ) -> Option<Canvas<()>> {
        let token = self
            .token
            .as_ref()
            .filter(|_| !self.dismissed && !self.matches.is_empty())?;
        let trigger = &self.triggers[token.trigger];
        let palette = Palette::current(cx);
        let mono = &cx.theme().mono_font_family;
        let max_height = px(210.).min(window.viewport_size().height * 0.4);
        let rows = v_flex()
            .id("plugin-completion-rows")
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(self.matches.iter().enumerate().map(|(index, &item)| {
                let item = &trigger.items[item];
                let dispatch = dispatch.clone();
                h_flex()
                    .id(("plugin-completion", index))
                    .debug_selector(|| format!("plugin-completion:{}", item.value))
                    .role(Role::ListBoxOption)
                    .aria_selected(index == self.selected)
                    .min_w_0()
                    .h(px(29.))
                    .flex_shrink_0()
                    .gap_1p5()
                    .px_2()
                    .rounded(RADIUS_CONTROL)
                    .cursor_pointer()
                    .when(index == self.selected, |row| row.bg(palette.selection()))
                    .hover(|row| row.bg(palette.selection()))
                    .children(composer::completion_avatar(item, workspace, cx))
                    .child(
                        Label::new(item.label.clone())
                            .text_sm()
                            .font_medium()
                            .text_color(palette.text_primary)
                            .min_w_0()
                            .max_w(relative(0.5))
                            .truncate(),
                    )
                    .children(item.badge.as_ref().map(|badge| {
                        Label::new(badge.clone())
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .min_w_0()
                            .max_w(relative(0.26))
                            .truncate()
                            .px_1()
                            .rounded(RADIUS_MICRO)
                            .bg(palette.inset_bg)
                    }))
                    .child(div().flex_1())
                    .when(item.value != item.label, |row| {
                        row.child(
                            Label::new(format!("{}{}", trigger.trigger, item.value))
                                .font_family(mono.clone())
                                .text_xs()
                                .text_color(palette.text_secondary)
                                .min_w_0()
                                .max_w(relative(0.38))
                                .truncate(),
                        )
                    })
                    .children(item.detail.as_ref().map(|detail| {
                        Label::new(detail.clone())
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .min_w_0()
                            .max_w(relative(0.36))
                            .truncate()
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        dispatch(PluginCompletionAction::Accept(Some(index)), window, cx);
                    })
            }));
        let title = trigger.title.clone();
        Some(
            canvas(
                move |bounds, window, cx| {
                    let viewport = window.viewport_size();
                    let chrome = px(if title.is_some() { 36. } else { 10. });
                    let above = bounds.top() - px(12.);
                    let below = viewport.height - bounds.bottom() - px(12.);
                    let open_above = above >= chrome + px(29.) || above >= below;
                    let room = if open_above { above } else { below };
                    let rows = rows.max_h(max_height.min((room - chrome).max(px(1.))));
                    let width = bounds.size.width.min(px(super::READING_WIDTH));
                    let mut popup = v_flex()
                        .id("plugin-textarea-completions")
                        .debug_selector(|| "plugin-textarea-completions".into())
                        .role(Role::ListBox)
                        .w(width)
                        .rounded(RADIUS_CARD)
                        .bg(palette.surface_bg)
                        .shadow_md()
                        .occlude()
                        .p_1()
                        .children(title.map(|title| {
                            h_flex().h(px(26.)).px_2().child(
                                Label::new(title)
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .min_w_0()
                                    .truncate(),
                            )
                        }))
                        .child(rows)
                        .into_any_element();
                    let size =
                        popup.layout_as_root(viewport.map(AvailableSpace::Definite), window, cx);
                    let y = if open_above {
                        bounds.top() - size.height - px(6.)
                    } else {
                        bounds.bottom() + px(6.)
                    };
                    let origin = point(bounds.left(), y);
                    if let Some(triggers) = popover_triggers {
                        // 候选可伸出浮卡。把它登记为浮卡的关联点击区域。
                        triggers.borrow_mut().push(Bounds::new(origin, size));
                    }
                    window.defer_draw(popup, origin, 3, None);
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}

struct PluginInput {
    action_id: String,
    declared: String,
    placeholder: String,
    state: Entity<InputState>,
    _subscription: Subscription,
}

struct PluginModelPicker {
    action: String,
    declared: DraftOptions,
    optimistic: Option<DraftOptions>,
    state: PickerState,
}

#[derive(Clone)]
struct SelectChoice {
    action_id: String,
    declared: Option<String>,
    value: String,
}

pub(super) fn initial_panel_open(value: Option<&str>) -> bool {
    value == Some("1")
}

impl TetherWindow {
    pub(super) fn intercept_plugin_overlay_key(
        &mut self,
        event: &KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.plugin_layer_exit_owns_focus(window) {
            return true;
        }
        if event.keystroke.key != "escape" {
            return false;
        }
        // 窗口拦截先于编辑器 action，补全菜单打开时优先关闭补全。
        let completion_dismissed = event
            .context_stack
            .iter()
            .any(|context| context.contains(PLUGIN_COMPLETION_CONTEXT))
            && self
                .plugins
                .cards
                .values()
                .flat_map(|card| card.widgets.values())
                .flat_map(|widgets| widgets.textareas.values())
                .any(|textarea| {
                    textarea.completions.as_ref().is_some_and(|completions| {
                        textarea.state.read(cx).focus_handle(cx).is_focused(window)
                            && completions.menu.borrow_mut().act(
                                PluginCompletionAction::Dismiss,
                                &textarea.state,
                                window,
                                cx,
                            )
                    })
                });
        if completion_dismissed {
            cx.notify();
            return true;
        }
        self.close_model_picker(window, cx, true)
            || self.dismiss_plugin_overlay_on_escape(window, cx)
    }

    pub(super) fn attach_plugins(
        &mut self,
        startup: io::Result<PluginStartup>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let PluginStartup {
            worker,
            mut updates,
            calls,
            stopped,
        } = match startup {
            Ok(startup) => startup,
            Err(error) => {
                self.plugins.error = Some(format!("启动插件后台失败：{error}").into());
                return;
            }
        };
        worker.observe_app_quit(stopped, cx);
        #[cfg(target_os = "macos")]
        {
            let events = worker.webview_events.clone();
            cx.spawn_in(window, async move |view, cx| {
                while let Ok((generation, event)) = events.recv().await {
                    if view
                        .update(cx, |view, _| {
                            view.plugin_webview.borrow_mut().event(generation, event);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        self.plugins.worker = Some(worker);
        self.plugins.discovery = Some(updates.clone());
        let mut discovery = updates.clone();
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(call) = calls.recv().await {
                // host.init 可以早于首次目录快照，等待清单以判断槽位是否可用。
                let needs_catalog = matches!(
                    call.method.as_str(),
                    "app.navigate"
                        | "ui.set_right_panel"
                        | "ui.set_command_tab"
                        | "ui.set_modal"
                        | "ui.set_surface"
                        | "ui.set_popover"
                );
                let catalog = if needs_catalog && discovery.borrow().scan == 0 {
                    discovery
                        .wait_for(|catalog| catalog.scan != 0)
                        .await
                        .ok()
                        .map(|catalog| catalog.clone())
                } else if needs_catalog {
                    Some(discovery.borrow().clone())
                } else {
                    None
                };
                if view
                    .update_in(cx, |view, window, cx| {
                        if let Some(catalog) =
                            catalog.filter(|catalog| catalog.scan != view.plugins.scan)
                        {
                            view.sync_plugin_catalog(catalog, window, cx);
                        }
                        view.handle_plugin_call(call, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |view, cx| {
            while updates.changed().await.is_ok() {
                let catalog = updates.borrow_and_update().clone();
                if view
                    .update_in(cx, |view, window, cx| {
                        view.sync_plugin_catalog(catalog, window, cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = view.update_in(cx, |view, window, cx| {
                view.close_plugin_modal(window, cx);
                if view.plugins.error.is_some() {
                    return;
                }
                view.close_plugin_popover(cx);
                view.plugins = PluginsState {
                    error: Some("插件后台已停止".into()),
                    ..Default::default()
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn sync_plugin_catalog(
        &mut self,
        catalog: PluginCatalog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rescanned = self.plugins.scan != catalog.scan;
        let changes = &catalog.changes;
        let last = self.plugins.revision;
        let global = rescanned || changes.revision == 0 || changes.global > last;
        let redraw = global
            || matches!(&self.view, View::Plugin(id) if changes.contexts.get(id).is_some_and(|r| *r > last))
            || changes.status.iter().any(|(id, revision)| {
                *revision > last
                    && (self.view == View::Plugins
                        || ((self.composer_id().is_some()
                            || self.plugins.tabs(&self.view).active.as_ref() == Some(id))
                            && catalog
                                .plugins
                                .get(id)
                                .is_some_and(|snapshot| snapshot.manifest.entries.composer_footer)))
            })
            || (changes.tags > last && self.session_list_visible())
            || (changes.annotations > last && self.conversation_visible())
            || (changes.settings > last && self.view == View::Settings)
            || self.plugins.visible.iter().any(|slot| {
                changes
                    .slots
                    .get(slot)
                    .is_some_and(|revision| *revision > last)
            })
            || (self.view == View::Plugins
                && changes.logs.iter().any(|(id, revision)| {
                    *revision > last
                        && self
                            .plugins
                            .cards
                            .get(id)
                            .is_some_and(|card| card.logs_visible.get())
                }));
        if !global {
            // 后台槽位也接收最新快照；下一次打开时无需等待插件重发。
            self.plugins.sync(catalog);
            if redraw {
                cx.notify();
            }
            return;
        }
        #[cfg(target_os = "macos")]
        for (id, card) in &self.plugins.cards {
            if rescanned
                || catalog.plugins.get(id).is_none_or(|next| {
                    !next.enabled
                        || next.restart_count != card.snapshot.restart_count
                        || (card.running() && next.state != PluginState::Running)
                })
            {
                self.plugin_webview.borrow_mut().revoke_files(id, None);
            }
        }
        self.plugins.sync(catalog);
        if self.plugins.dialog.as_ref().is_some_and(|dialog| {
            !self
                .plugins
                .cards
                .get(&dialog.plugin_id)
                .is_some_and(PluginCard::rail_enabled)
        }) {
            self.finish_plugin_dialog(false, window, cx);
        }
        if matches!(&self.view, View::Plugin(id) if !self.plugins.cards.get(id).is_some_and(PluginCard::rail_enabled))
        {
            self.change_view(View::Command, window, cx);
        }
        let available = |id: &String| {
            self.plugins
                .cards
                .get(id)
                .is_some_and(PluginCard::rail_enabled)
        };
        self.plugins.right.views.retain(|_, state| {
            state
                .active
                .as_ref()
                .is_none_or(|s| available(&s.plugin_id))
                && state
                    .last_entry
                    .as_ref()
                    .is_none_or(|(id, _)| available(id))
        });

        self.plugins
            .card_widths
            .retain(|id, _| self.plugins.cards.contains_key(id));
        self.plugins
            .panel_widths
            .retain(|id, _| self.plugins.cards.contains_key(id));
        let cards = &self.plugins.cards;
        self.plugins.tabs_by_view.retain(|owner, tabs| {
            if let View::Plugin(id) = owner {
                if !cards.get(id).is_some_and(PluginCard::accepts_tabs) {
                    return false;
                }
            }
            tabs.items.retain_mut(|tab| {
                if matches!(&tab.return_view, Some(View::Plugin(id)) if !available(id)) {
                    tab.return_view = None;
                }
                cards.get(&tab.plugin_id).is_some_and(|card| {
                    card.snapshot.enabled
                        && card.running()
                        && card
                            .snapshot
                            .manifest
                            .slots
                            .contains(&PluginSlot::CommandTab)
                })
            });
            tabs.entries
                .retain(|id, _| tabs.items.iter().any(|t| &t.plugin_id == id));
            tabs.active
                .take_if(|id| !tabs.items.iter().any(|t| &t.plugin_id == id));
            !tabs.items.is_empty()
        });
        if self.plugins.right.inspector.as_ref().is_some_and(|state| {
            !self.plugins.cards.get(&state.plugin_id).is_some_and(|c| {
                c.snapshot.enabled
                    && c.running()
                    && c.snapshot.manifest.slots.contains(&PluginSlot::RightPanel)
            })
        }) {
            self.dismiss_visible_panel(cx);
        }
        if self.plugin_panel_open
            && self.plugins.right.panel_plugin.as_ref().is_some_and(|id| {
                !self.plugins.cards.get(id).is_some_and(|c| {
                    c.snapshot.enabled
                        && c.running()
                        && c.snapshot.manifest.slots.contains(&PluginSlot::RightPanel)
                })
            })
        {
            self.set_plugin_panel_open(false, cx);
            self.plugins.right.panel_plugin = None;
        }
        if self.plugins.modal.as_ref().is_some_and(|modal| {
            rescanned
                || !self
                    .plugins
                    .cards
                    .get(&modal.plugin_id)
                    .is_some_and(|card| {
                        card.snapshot.enabled
                            && card.running()
                            && card.snapshot.restart_count == modal.restart_count
                    })
        }) {
            self.close_plugin_modal(window, cx);
        }
        if self.plugins.right.popover.as_ref().is_some_and(|popover| {
            !self
                .plugins
                .cards
                .get(&popover.plugin_id)
                .is_some_and(PluginCard::popover_available)
        }) {
            self.close_plugin_popover(cx);
        }
        #[cfg(target_os = "macos")]
        self.sync_plugin_webview(window, cx);
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn load_test_right_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("panel");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("plugin.toml"),
            r#"
protocol_version = 3
id = "panel"
name = "测试面板"
version = "1"
entry = "python3 main.py"
slots = ["right_panel"]
"#,
        )
        .unwrap();
        let runtime = Arc::new(
            tether_core::TetherRuntime::new(tether_core::SqliteStore::open_in_memory().unwrap())
                .unwrap(),
        );
        let host = tether_plugins::PluginHost::discover_in_with_settings(
            runtime,
            [root.path()],
            tether_plugins::settings::PluginSettingsStore::new(
                root.path().join("settings.json"),
                Arc::new(tether_plugins::settings::MemorySecretStore::default()),
            ),
        );
        self.sync_plugin_catalog(
            PluginCatalog {
                scan: 1,
                plugins: BTreeMap::from([(
                    "panel".into(),
                    Arc::new(host.snapshot("panel").unwrap()),
                )]),
                ..Default::default()
            },
            window,
            cx,
        );
    }

    // 只有前台标签能消费来源。后台关闭和标题更新都不能打断当前导航。
    pub(super) fn take_tab_return_view(&mut self, id: &str) -> Option<View> {
        if self.view != View::Command || self.plugins.tabs(&self.view).active.as_deref() != Some(id)
        {
            return None;
        }
        let tab = self
            .plugins
            .tabs_mut(&self.view)
            .items
            .iter_mut()
            .find(|t| t.plugin_id == id)?;
        let View::Plugin(owner) = tab.return_view.take()? else {
            return None;
        };
        let card = self.plugins.cards.get(&owner)?;
        (card.snapshot.enabled && card.snapshot.manifest.slots.contains(&PluginSlot::MainView))
            .then_some(View::Plugin(owner))
    }

    pub(super) fn file_context(&self, file_source: &FileSource) -> tether_plugins::FileContext {
        self.file_context_in(file_source, &self.view)
    }

    fn file_context_in(
        &self,
        file_source: &FileSource,
        view: &View,
    ) -> tether_plugins::FileContext {
        let mut context = tether_plugins::FileContext {
            view: match view {
                View::Plugin(id) => format!("plugin:{id}"),
                view => view.key().to_owned(),
            },
            workspace_id: None,
            session_id: None,
        };
        if let FileSource::Session(id) = file_source {
            if let Some(row) = self
                .state
                .sessions
                .iter()
                .find(|row| row.session.id == id.as_ref())
            {
                context.workspace_id = Some(row.session.workspace_id.clone());
                context.session_id = Some(row.session.id.clone());
            }
        } else if matches!(file_source, FileSource::Unavailable) {
            return context;
        } else if let View::Plugin(id) = view {
            if let Some(focus) = self
                .plugins
                .cards
                .get(id)
                .and_then(|card| card.snapshot.view_context.as_ref())
            {
                context.workspace_id = focus.workspace_id.clone().filter(|id| {
                    self.state
                        .workspaces
                        .iter()
                        .any(|workspace| workspace.id == *id)
                });
                context.session_id = focus.session_id.clone().filter(|id| {
                    self.state.sessions.iter().any(|row| {
                        row.session.id == *id
                            && Some(&row.session.workspace_id) == context.workspace_id.as_ref()
                    })
                });
            }
        } else if *view == View::Command {
            let session = self.state.active().map(|row| &row.session);
            context.session_id = session.map(|s| s.id.clone());
            context.workspace_id = session
                .map(|s| s.workspace_id.clone())
                .or_else(|| self.draft_workspace().map(|w| w.id.clone()));
        }
        context
    }

    fn plugin_markdown_workspace(&self) -> Option<std::path::PathBuf> {
        let id = self.file_context(&FileSource::Focus).workspace_id?;
        self.state
            .workspaces
            .iter()
            .find(|w| w.id == id)
            .map(|w| w.path.clone())
    }

    pub(super) fn plugin_panel(
        &mut self,
        overlay: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let workspace = self.plugin_markdown_workspace();
        let id = if self.panel_open() {
            self.plugins.visible_panel_id().map(str::to_owned)
        } else {
            self.plugins.exiting_panel.clone()
        };
        let card = id.as_ref().and_then(|id| self.plugins.cards.get_mut(id));
        let scroll = card.as_ref().map(|c| c.panel_scroll.clone());
        let title = card
            .as_ref()
            .map_or("插件面板", |card| &card.snapshot.manifest.name)
            .to_owned();
        let placeholder = if self.startup_error.is_some() || self.plugins.error.is_some() {
            "插件宿主不可用"
        } else if self.plugins.scan == 0 && card.is_none() {
            "正在发现插件…"
        } else {
            match card.as_ref().map(|card| &card.snapshot.state) {
                Some(PluginState::Crashed { .. }) => "插件面板不可用",
                Some(_) => "正在加载面板…",
                None => "暂无可用的插件面板",
            }
        };
        let webview = card
            .as_ref()
            .is_some_and(|card| card.snapshot.manifest.webview_owns(PluginSlot::RightPanel));
        let custom_header = self.startup_error.is_none()
            && self.plugins.error.is_none()
            && card.as_ref().is_some_and(|card| {
                card.running() && card.snapshot.enabled && !card.snapshot.manifest.panel_header
            });
        let content = if webview {
            id.as_deref().map(|id| {
                self.plugin_surface(id, PluginSlot::RightPanel, window, cx)
                    .into_any_element()
            })
        } else {
            card.and_then(|card| {
                card.render_slot(
                    PluginSlot::RightPanel,
                    custom_header,
                    workspace.as_deref(),
                    &self.state,
                    &self.thumbnails,
                    &self.plugins.right_panel_triggers,
                    &self.plugins.popover_triggers,
                    None,
                    &mut None,
                    window,
                    cx,
                )
            })
        };
        let content = content.or_else(|| {
            let id = id.as_deref()?;
            self.surface_morph
                .preview(id, PluginSlot::RightPanel)
                .map(|root| surface_preview(root, cx))
        });
        let web_mounted = self
            .plugin_webview_target()
            .is_some_and(|(_, slot)| slot == PluginSlot::RightPanel);
        let panel_toast = web_mounted
            .then(|| self.toast_element(true, window, cx))
            .flatten();
        // WebView 的加载提示也是一个元素，须等页面就绪后再交给插件提供关闭入口。
        #[cfg(target_os = "macos")]
        let web_ready = web_mounted && self.plugin_webview.borrow().document_ready();
        #[cfg(not(target_os = "macos"))]
        let web_ready = false;
        let show_header =
            !custom_header || content.is_none() || (webview && !web_ready) || panel_toast.is_some();
        let palette = Palette::current(cx);
        v_flex()
            .id("plugin-right-panel")
            .debug_selector(|| "plugin-right-panel".into())
            .relative()
            .w(self.right_panel_width(window))
            .flex_shrink_0()
            .when(show_header, |panel| {
                panel.child(
                    h_flex()
                        .debug_selector(|| "plugin-panel-header".into())
                        // 浮层从窗口顶部开始，跨过内侧描边与全局顶栏对齐。
                        .when(overlay, |header| header.mt(px(-1.)))
                        .h(px(CHROME_TOP))
                        .flex_shrink_0()
                        .gap_1()
                        .px_2()
                        .border_b_1()
                        .border_color(palette.hairline)
                        .child(
                            Label::new(title)
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_medium(),
                        )
                        .children(
                            panel_toast
                                .map(|toast| toast.debug_selector(|| "plugin-panel-toast".into())),
                        )
                        .child(
                            icon_button("close-plugin-panel", AppIcon::Close, "关闭插件面板")
                                .debug_selector(|| "close-plugin-panel".into())
                                .size(px(22.))
                                .text_color(palette.text_secondary)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.dismiss_visible_panel(cx);
                                })),
                        ),
                )
            })
            .child(
                v_flex()
                    .id("plugin-content")
                    .when(!webview, |el| {
                        el.opacity(self.surface_morph.content_opacity())
                    })
                    .flex_1()
                    .min_h_0()
                    .when_else(
                        webview || !show_header,
                        |el| el.overflow_hidden(),
                        |el| {
                            el.p_3()
                                .overflow_y_scroll()
                                .when_some(scroll, |el, scroll| el.track_scroll(&scroll))
                        },
                    )
                    .child(content.unwrap_or_else(|| {
                        Label::new(placeholder)
                            .text_sm()
                            .text_color(palette.text_secondary)
                            .into_any_element()
                    })),
            )
            .children(self.surface_handle(tether_plugins::SurfaceMode::Panel, window, cx))
    }

    fn plugin_slot_menu_open(&self, slot: PluginSlot, plugin: &str) -> bool {
        let prefix = format!("plugin/{:?}/{plugin}/", Surface::Slot(slot));
        self.open_overlays
            .iter()
            .any(|key| key.starts_with(&prefix))
    }

    pub(super) fn right_panel_menu_open(&self) -> bool {
        self.plugins
            .visible_panel_id()
            .is_some_and(|id| self.plugin_slot_menu_open(PluginSlot::RightPanel, id))
    }

    pub(super) fn plugin_status(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let items = self
            .plugins
            .cards
            .values()
            .flat_map(|card| &card.snapshot.status_items);
        let content: Vec<_> = items.map(|item| pill(item.label.clone(), cx)).collect();
        (!content.is_empty()).then(|| {
            h_flex()
                .id("plugin-status")
                .w_full()
                .gap_2()
                .flex_wrap()
                .children(content)
        })
    }

    pub(super) fn plugin_rich_block(
        &mut self,
        plugin_id: &str,
        key: u64,
        language: &str,
        code: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(SharedString, AnyElement)> {
        let workspace = self.plugin_markdown_workspace();
        let card = self.plugins.cards.get_mut(plugin_id)?;
        let plugin = &card.snapshot.manifest.id;
        let surface = Surface::Block(key);
        // 挂载点独立持有渲染结果，超预算单块或多块并排时也不会每帧重发 RPC。
        let state = window.use_keyed_state(
            SharedString::from(format!("plugin-block/{plugin}/{key}")),
            cx,
            |_, _| None::<Rc<PluginBlock>>,
        );
        let matches = |block: &&Rc<PluginBlock>| block.language == language && block.source == code;
        let block = if let Some(block) = state.read(cx).as_ref().filter(matches) {
            block.clone()
        } else {
            let block = if let Some(block) = card.blocks.get_mut(&key).as_deref().filter(matches) {
                block.clone()
            } else {
                let worker = self.plugins.worker.as_ref()?;
                let block = Rc::new(PluginBlock {
                    language: language.to_owned(),
                    source: code.to_owned(),
                    output: OnceCell::new(),
                });
                let id = plugin.clone();
                let receive = worker.render_rich_block(
                    id.clone(),
                    block.language.clone(),
                    block.source.clone(),
                );
                card.blocks.insert(key, block.clone(), block.bytes());
                let pending = Rc::downgrade(&block);
                cx.spawn(async move |view, cx| {
                    if let Ok(Ok(output)) = receive.await {
                        let Some(block) = pending.upgrade() else {
                            return;
                        };
                        let _ = block.output.set(output);
                        let _ = view.update(cx, |view, cx| {
                            if let Some(card) = view.plugins.cards.get_mut(&id) {
                                if card
                                    .blocks
                                    .get_mut(&key)
                                    .is_some_and(|cached| Rc::ptr_eq(cached, &block))
                                {
                                    card.blocks.insert(key, block.clone(), block.bytes());
                                }
                                cx.notify();
                            }
                        });
                    }
                })
                .detach();
                block
            };
            state.update(cx, |current, _| *current = Some(block.clone()));
            block
        };
        let output = block.output.get()?;
        let widgets = card.widgets.entry(surface).or_default();
        widgets.block = Rc::downgrade(&block);
        let tree = PluginRenderer {
            plugin,
            slot: surface,
            fixed_main: false,
            markdown_workspace: workspace.as_deref(),
            file_source: FileSource::Focus,
            thumbnails: &self.thumbnails,
            console: &self.state,
            right_panel_triggers: &self.plugins.right_panel_triggers,
            popover_triggers: &self.plugins.popover_triggers,
            header_tabs: None,
            context_actions: &mut None,
            shared_diffs: None,
            widgets,
            window,
            surface_background: Palette::current(cx).canvas_bg,
            cx,
            primary_foreground: None,
            frame: Default::default(),
            stretch_width: true,
        }
        .root(&output.node);
        Some((
            output
                .label
                .clone()
                .unwrap_or_else(|| language.to_owned())
                .into(),
            tree,
        ))
    }

    pub(super) fn open_plugin_notification(
        &mut self,
        callback: PluginNotification,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.scan == 0 {
            if let Some(mut discovery) = self.plugins.discovery.clone() {
                cx.spawn_in(window, async move |view, cx| {
                    let catalog = discovery
                        .wait_for(|catalog| catalog.scan != 0)
                        .await
                        .ok()
                        .map(|catalog| catalog.clone());
                    let _ = view.update_in(cx, |view, window, cx| {
                        if view.plugins.scan == 0 {
                            if let Some(catalog) = catalog {
                                view.sync_plugin_catalog(catalog, window, cx);
                            }
                        }
                        view.dispatch_plugin_notification(callback, window, cx);
                    });
                })
                .detach();
                return;
            }
        }
        self.dispatch_plugin_notification(callback, window, cx);
    }

    fn dispatch_plugin_notification(
        &mut self,
        callback: PluginNotification,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let PluginNotification {
            plugin_id,
            action_id,
            payload,
            fallback_session_id,
        } = callback;
        let available = self.plugins.cards.get(&plugin_id).is_some_and(|card| {
            card.snapshot.enabled
                && (fallback_session_id.is_none()
                    || (card.running() && card.snapshot.manifest.entries.session_notifications))
        });
        let result = self
            .plugins
            .worker
            .as_ref()
            .filter(|_| available)
            .and_then(|worker| {
                worker.dispatch_action(plugin_id, action_id, payload, "notification", None)
            });
        cx.spawn_in(window, async move |view, cx| {
            let message = match result {
                Some(reply) => match reply.await {
                    Ok(Ok(())) => return,
                    Ok(Err(error)) => format!("发送插件操作失败：{error}"),
                    Err(_) => "插件后台已停止".into(),
                },
                None => "插件后台不可用".into(),
            };
            let _ = view.update_in(cx, |view, window, cx| {
                if let Some(id) = fallback_session_id {
                    view.select_session(&id, window, cx);
                } else {
                    view.toast(ToastKind::Warning, message, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn plugin_action(
        &mut self,
        plugin: &str,
        action: &str,
        payload: Value,
        origin: (&'static str, Option<PluginSlot>),
        on_sent: impl FnOnce(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.plugin_action_with_result(
            plugin,
            action,
            payload,
            origin,
            move |view, sent| {
                if sent {
                    on_sent(view);
                }
            },
            cx,
        );
    }

    fn plugin_action_with_result(
        &mut self,
        plugin: &str,
        action: &str,
        payload: Value,
        origin: (&'static str, Option<PluginSlot>),
        on_result: impl FnOnce(&mut Self, bool) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.plugins.worker.as_ref().and_then(|worker| {
            worker.dispatch_action(
                plugin.to_owned(),
                action.to_owned(),
                payload,
                origin.0,
                origin.1,
            )
        }) else {
            on_result(self, false);
            self.toast(ToastKind::Warning, "插件后台不可用", cx);
            return;
        };
        cx.spawn(async move |view, cx| {
            let result = result.await;
            let _ = view.update(cx, |view, cx| {
                on_result(view, matches!(result, Ok(Ok(()))));
                match result {
                    Ok(Ok(())) => cx.notify(),
                    Ok(Err(error)) => {
                        view.toast(ToastKind::Warning, format!("发送插件操作失败：{error}"), cx)
                    }
                    Err(_) => view.toast(ToastKind::Warning, "插件后台已停止", cx),
                }
            });
        })
        .detach();
    }
}

impl PluginCard {
    fn frontend_only(&self) -> bool {
        let manifest = &self.snapshot.manifest;
        manifest.webview.is_some() && manifest.entry.is_none()
    }

    fn declarative_bot_only(&self) -> bool {
        let manifest = &self.snapshot.manifest;
        manifest.entry.is_none() && manifest.webview.is_none() && !manifest.bots.is_empty()
    }

    fn accepts_tabs(&self) -> bool {
        self.snapshot.enabled
            && self
                .snapshot
                .manifest
                .entries
                .rail
                .as_ref()
                .is_some_and(|rail| rail.context_actions)
    }

    fn rail_enabled(&self) -> bool {
        self.snapshot.enabled
    }

    fn running(&self) -> bool {
        self.snapshot.state == PluginState::Running
    }

    fn fixed_main(&self, slot: PluginSlot) -> bool {
        slot == PluginSlot::CommandTab
            || slot == PluginSlot::MainView
                && self
                    .snapshot
                    .manifest
                    .entries
                    .rail
                    .as_ref()
                    .is_some_and(|entry| entry.effective_main_layout() == MainLayout::Fixed)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_slot(
        &mut self,
        slot: PluginSlot,
        fixed_main: bool,
        markdown_workspace: Option<&std::path::Path>,
        console: &ConsoleState,
        thumbnails: &Rc<RefCell<attachments::ThumbnailCache>>,
        right_panel_triggers: &OverlayTriggers,
        popover_triggers: &OverlayTriggers,
        header_tabs: Option<&ViewTabs>,
        context_actions: &mut Option<Div>,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
    ) -> Option<AnyElement> {
        if !self.running() {
            return None;
        }
        let root = self.snapshot.views.get(&slot)?;
        let palette = Palette::current(cx);
        Some(
            PluginRenderer {
                plugin: &self.snapshot.manifest.id,
                slot: Surface::Slot(slot),
                fixed_main,
                markdown_workspace,
                file_source: FileSource::Focus,
                thumbnails,
                console,
                right_panel_triggers,
                popover_triggers,
                header_tabs,
                context_actions,
                shared_diffs: Some(&mut self.shared_diffs),
                widgets: self.widgets.entry(Surface::Slot(slot)).or_default(),
                window,
                surface_background: match slot {
                    PluginSlot::Popover | PluginSlot::Modal | PluginSlot::SettingsSection => {
                        palette.surface_bg
                    }
                    PluginSlot::LeftSidebar | PluginSlot::RightPanel => palette.sidebar_bg,
                    PluginSlot::MainView
                    | PluginSlot::MainHeader
                    | PluginSlot::HeaderTools
                    | PluginSlot::CommandTab => palette.canvas_bg,
                },
                cx,
                primary_foreground: None,
                frame: Default::default(),
                stretch_width: true,
            }
            .root(root),
        )
    }
}

impl PluginsState {
    pub(super) fn shared_editor_focused(&self, id: &str, window: &Window, cx: &App) -> bool {
        self.cards.get(id).is_some_and(|card| {
            card.shared_diffs
                .editors
                .values()
                .any(|diff| diff.editor.read(cx).has_focus(window, cx))
        })
    }

    pub(super) fn main_preview(&self, id: &str, cx: &App) -> Option<AnyElement> {
        let root = self
            .cards
            .get(id)?
            .snapshot
            .views
            .get(&PluginSlot::MainView)?;
        Some(surface_preview(root, cx))
    }

    pub(super) fn accepts_tabs(&self, view: &View) -> bool {
        match view {
            View::Command => true,
            View::Plugin(id) => self.cards.get(id).is_some_and(PluginCard::accepts_tabs),
            _ => false,
        }
    }

    pub(super) fn tabs(&self, view: &View) -> &ViewTabs {
        static EMPTY: std::sync::LazyLock<ViewTabs> = std::sync::LazyLock::new(ViewTabs::default);
        self.tabs_by_view.get(view).unwrap_or(&EMPTY)
    }

    pub(super) fn tabs_mut(&mut self, view: &View) -> &mut ViewTabs {
        self.tabs_by_view.entry(view.clone()).or_default()
    }

    pub(super) fn select_session_tab(&mut self) {
        let tabs = self.tabs_mut(&View::Command);
        tabs.active = None;
        // 普通辅助标签随会话切换清除来源。渐进表面的入口仍归原视图所有。
        for tab in &mut tabs.items {
            if !tabs.entries.contains_key(&tab.plugin_id) {
                tab.return_view = None;
            }
        }
    }

    pub(super) fn right_panel_available(&self, plugin: &str) -> bool {
        self.cards.get(plugin).is_some_and(|card| {
            card.snapshot.enabled
                && card
                    .snapshot
                    .manifest
                    .slots
                    .contains(&PluginSlot::RightPanel)
        })
    }

    pub(super) fn right_panel_allowed(&self, plugin: &str, view: &View) -> bool {
        self.right_panel_available(plugin)
            && match view {
                View::Plugin(owner) => owner == plugin,
                View::Command => {
                    let manifest = &self.cards[plugin].snapshot.manifest;
                    !manifest.slots.contains(&PluginSlot::MainView)
                        || manifest.entries.header_actions.iter().any(|a| {
                            a.scope == Some(tether_plugins::ActionScope::Context)
                                && a.accepts_view(manifest, "command", false)
                                && a.surface_modes(&manifest.slots)
                                    .contains(&tether_plugins::SurfaceMode::Panel)
                        })
                }
                _ => false,
            }
    }

    pub(super) fn begin_frame(&mut self, cx: &App) {
        self.system_triggers.borrow_mut().clear();
        self.popover_triggers.borrow_mut().clear();
        self.right_panel_triggers.borrow_mut().clear();
        for card in self.cards.values_mut() {
            let shared = &mut card.shared_diffs;
            if shared.editors.len() > RETAINED_EDITORS {
                shared
                    .editors
                    .retain(|key, diff| shared.mounted.contains(key) || diff.has_edits(cx));
            }
            shared.mounted.clear();
            card.widgets.retain(|surface, widgets| {
                if matches!(surface, Surface::Block(_)) && widgets.block.strong_count() == 0 {
                    return widgets.has_edits(cx);
                }
                if widgets.rendered_widgets.is_empty() {
                    widgets.prune_editors(cx);
                }
                widgets.rendered_widgets.clear();
                true
            });
        }
    }

    pub(super) fn preferred_panel_width(&self, view: &View) -> Pixels {
        let Some(id) = self
            .exiting_panel
            .as_deref()
            .or_else(|| self.right_panel_target(view))
        else {
            return px(PLUGIN_PANEL_WIDTH);
        };
        self.panel_widths.get(id).copied().unwrap_or_else(|| {
            px(self
                .cards
                .get(id)
                .and_then(|card| card.snapshot.manifest.right_panel_width)
                .map_or(PLUGIN_PANEL_WIDTH, f32::from))
        })
    }

    pub(super) fn visible_panel_id(&self) -> Option<&str> {
        self.right
            .inspector
            .as_ref()
            .map(|s| s.plugin_id.as_str())
            .or(self.right.panel_plugin.as_deref())
    }

    pub(super) fn right_panel_target(&self, view: &View) -> Option<&str> {
        if let Some(id) = self.right.inspector.as_ref().map(|s| s.plugin_id.as_str()) {
            return (*view != View::BotWeb).then_some(id);
        }
        self.persistent_panel_target(view)
    }

    fn persistent_panel_target(&self, view: &View) -> Option<&str> {
        if let Some(id) = self.right.panel_plugin.as_deref() {
            return self.right_panel_allowed(id, view).then_some(id);
        }
        if let View::Plugin(id) = view {
            if self.right_panel_allowed(id, view) {
                return self.cards.get_key_value(id).map(|(id, _)| id.as_str());
            }
        }
        self.cards
            .keys()
            .find(|id| self.right_panel_allowed(id, view))
            .map(String::as_str)
    }

    pub(super) fn rich_block_owner(&self, language: &str) -> Option<&str> {
        self.cards
            .values()
            .find(|card| {
                card.snapshot.enabled
                    && card
                        .snapshot
                        .manifest
                        .rich_blocks
                        .iter()
                        .any(|lang| lang.eq_ignore_ascii_case(language))
            })
            .map(|card| card.snapshot.manifest.id.as_str())
    }
    pub(super) fn route_session_notification(
        &self,
        session_id: &str,
        request_id: Option<&str>,
        event_kind: SessionNotificationEvent,
        app_active: bool,
        active_plugin_view: Option<&str>,
        payload: &mut NotificationPayload,
    ) -> bool {
        // cards 是 BTreeMap，首个命中项即插件 ID 字典序最小者。
        for (id, card) in &self.cards {
            if !card.snapshot.enabled
                || !card.running()
                || !card.snapshot.manifest.entries.session_notifications
            {
                continue;
            }
            let Some(route) = card.snapshot.session_notifications.get(session_id) else {
                continue;
            };
            if route.request_id.is_some() && route.request_id.as_deref() != request_id {
                continue;
            }
            if route.suppress_events.contains(&event_kind)
                || (route.suppress_when_view_active
                    && app_active
                    && active_plugin_view == Some(id.as_str()))
            {
                return false;
            }
            if let Some(action_id) = &route.action_id {
                payload.target = NotificationTarget::Plugin(PluginNotification {
                    plugin_id: id.clone(),
                    action_id: action_id.clone(),
                    payload: route.payload.clone().unwrap_or_default(),
                    fallback_session_id: Some(session_id.into()),
                });
                if let Some(subtitle) = &route.subtitle {
                    payload.subtitle = Some(subtitle.clone());
                }
            }
            return true;
        }
        true
    }

    fn sync(&mut self, catalog: PluginCatalog) {
        self.revision = catalog.changes.revision;
        if self.scan != catalog.scan {
            self.cards.clear();
            self.scan = catalog.scan;
        }
        self.install_root = catalog.install_root;
        self.issues = catalog.issues;
        self.error = catalog.error.map(Into::into);
        self.cards.retain(|id, _| catalog.plugins.contains_key(id));
        for (id, snapshot) in catalog.plugins {
            match self.cards.entry(id) {
                Entry::Occupied(mut entry) => {
                    let card = entry.get_mut();
                    if Arc::ptr_eq(&card.snapshot, &snapshot) {
                        continue;
                    }
                    if snapshot.state != PluginState::Running
                        || card.snapshot.restart_count != snapshot.restart_count
                    {
                        card.widgets.clear();
                        card.panel_scroll = ScrollHandle::new();
                        card.shared_diffs = SharedDiffs::default();
                    }
                    card.snapshot = snapshot;
                }
                Entry::Vacant(entry) => {
                    entry.insert(PluginCard {
                        startup_enabled: snapshot.enabled,
                        blocks: RenderCache::new(PLUGIN_BLOCK_CACHE_CAPACITY, PLUGIN_BLOCK_BYTES),
                        snapshot,
                        widgets: BTreeMap::new(),
                        shared_diffs: SharedDiffs::default(),
                        panel_scroll: ScrollHandle::new(),
                        logs_open: false,
                        logs_visible: Cell::default(),
                        settings: settings::PluginSettingsForm::default(),
                    });
                }
            }
        }
    }

    fn widgets_mut(&mut self, plugin: &str, slot: Surface) -> Option<&mut PluginWidgets> {
        self.cards.get_mut(plugin)?.widgets.get_mut(&slot)
    }
}

/// 记录触发控件的可见范围，沿用子元素的布局。
pub(super) struct OverlayTrigger {
    child: AnyElement,
    triggers: OverlayTriggers,
}

impl OverlayTrigger {
    pub(super) fn wrap(child: AnyElement, triggers: &OverlayTriggers) -> AnyElement {
        Self {
            child,
            triggers: triggers.clone(),
        }
        .into_any()
    }
}

impl Element for OverlayTrigger {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.triggers
            .borrow_mut()
            .push(bounds.intersect(&window.content_mask().bounds));
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

struct PluginRenderer<'a, 'cx> {
    plugin: &'a str,
    slot: Surface,
    fixed_main: bool,
    markdown_workspace: Option<&'a std::path::Path>,
    file_source: FileSource,
    thumbnails: &'a Rc<RefCell<attachments::ThumbnailCache>>,
    console: &'a ConsoleState,
    right_panel_triggers: &'a OverlayTriggers,
    popover_triggers: &'a OverlayTriggers,
    header_tabs: Option<&'a ViewTabs>,
    context_actions: &'a mut Option<Div>,
    shared_diffs: Option<&'a mut SharedDiffs>,
    widgets: &'a mut PluginWidgets,
    window: &'a mut Window,
    cx: &'a mut Context<'cx, TetherWindow>,
    primary_foreground: Option<Hsla>,
    frame: style::NodeFrame,
    surface_background: Hsla,
    stretch_width: bool,
}

impl PluginRenderer<'_, '_> {
    fn root(self, node: &UiNode) -> AnyElement {
        let id = ElementId::from(SharedString::from(format!(
            "plugin-surface/{}/{:?}",
            self.plugin, self.slot
        )));
        let window = self.window;
        let child = window.with_element_namespace(id.clone(), |window| {
            PluginRenderer { window, ..self }.render_root(node)
        });
        // 绝对定位不参与父级尺寸计算。将其绘制和命中区域一起限制在插件根与槽位的交集内。
        let absolute = |n: &UiNode| {
            n.node_style()
                .is_some_and(|s| s.position == Some(tether_plugins::ui::NodePosition::Absolute))
        };
        let mut clip = false;
        node.visit(&mut |n| clip |= absolute(n));
        let child = if absolute(node) {
            div()
                .relative()
                .size_full()
                .overflow_hidden()
                .child(child)
                .into_any_element()
        } else {
            child
        };
        PluginSurfaceTree { id, child, clip }.into_any()
    }

    fn render_root(&mut self, node: &UiNode) -> AnyElement {
        self.widgets.rendered_inputs.clear();
        self.widgets.retain_questions(node, self.cx);
        self.widgets.rendered_widgets.clear();
        let tree = self
            .node(node, "root".into(), false)
            .unwrap_or_else(|| div().into_any_element());
        let rendered = &self.widgets.rendered_widgets;
        self.widgets
            .message_disclosures
            .retain(|key, _| rendered.contains(key));
        self.widgets
            .timeline_views
            .retain(|key, _| rendered.contains(key));
        // 保留临时隐藏的字段（例如折叠区或标签页），并在动态列表积累旧键时回收。
        // 当前树中的控件一直保留，包括大列表中的文本编辑状态。
        macro_rules! prune {
            ($($field:ident),+ $(,)?) => {
                $(if self.widgets.$field.len() > RETAINED_WIDGETS_PER_KIND {
                    self.widgets.$field.retain(|key, _| rendered.contains(key));
                })+
            };
        }
        if self.widgets.inputs.len() > RETAINED_WIDGETS_PER_KIND {
            self.widgets
                .inputs
                .retain(|key, input| rendered.contains(key) || input.has_edits(self.cx));
        }
        prune!(
            tabs,
            expanded,
            scrolls,
            panel_scrolls,
            selects,
            model_pickers,
            switches,
            checkboxes
        );
        self.widgets.prune_editors(self.cx);
        tree
    }

    fn node(
        &mut self,
        node: &UiNode,
        path: SharedString,
        stretch_height: bool,
    ) -> Option<AnyElement> {
        let path = if let Some(key) = node.key() {
            let path = SharedString::from(format!("key/{key}"));
            let kind = match node {
                UiNode::Input { .. } => Some(PluginInputKind::Input),
                UiNode::Textarea { .. } => Some(PluginInputKind::Textarea),
                _ => None,
            };
            if let Some(kind) = kind {
                self.widgets.rendered_inputs.insert(path.clone(), kind);
            }
            path
        } else {
            path
        };
        if matches!(
            node,
            UiNode::Input { .. }
                | UiNode::DiffEditor(_)
                | UiNode::Textarea { .. }
                | UiNode::Tabs { .. }
                | UiNode::Collapsible { .. }
                | UiNode::Scroll { .. }
                | UiNode::Select { .. }
                | UiNode::ModelPicker { .. }
                | UiNode::Switch { .. }
                | UiNode::Checkbox { .. }
                | UiNode::ChatMessage(_)
                | UiNode::ChatTimeline(_)
        ) {
            self.widgets.rendered_widgets.insert(path.clone());
        }
        let appearance = match node {
            UiNode::Box { enter, visible, .. }
            | UiNode::Card { enter, visible, .. }
            | UiNode::Section { enter, visible, .. }
            | UiNode::Alert { enter, visible, .. } => Some((*enter, *visible)),
            _ => None,
        };
        let motion = if let Some((enter, visible)) = appearance {
            let shown = visible.unwrap_or(true);
            let id = ElementId::from((ElementId::from("plugin-node-motion"), path.clone()));
            let mounted = self
                .window
                .use_keyed_state((id.clone(), "declared"), self.cx, |_, _| false);
            let first = !*mounted.read(self.cx);
            if first {
                mounted.update(self.cx, |mounted, _| *mounted = true);
            }
            let duration =
                if first && !matches!(enter, Some(UiEntrance::Fade | UiEntrance::SlideUp)) {
                    std::time::Duration::ZERO
                } else {
                    self.cx.theme().motion_tokens().duration_fast
                };
            let sample = motion::presence(id, shown, duration, self.window, self.cx);
            if !sample.should_render() {
                return Some(div().into_any_element());
            }
            Some((enter, visible, sample.progress))
        } else {
            None
        };
        let reveal_path = path.clone();
        let inherited = self.primary_foreground;
        let frame = self.sample_style(node, &path);
        let previous = std::mem::replace(&mut self.frame, frame);
        if matches!(
            node,
            UiNode::Box { .. }
                | UiNode::Row { .. }
                | UiNode::Column { .. }
                | UiNode::Card { .. }
                | UiNode::Grid { .. }
                | UiNode::Section { .. }
        ) {
            self.primary_foreground = self.frame.foreground.or(inherited);
        }
        let element = self.render_element(node, path, stretch_height);
        self.primary_foreground = inherited;
        self.frame = previous;
        let element = element?;
        Some(match motion {
            Some((enter, visible, progress)) if progress < 1. => {
                let content = div()
                    .relative()
                    .when(enter == Some(UiEntrance::SlideUp), |el| {
                        el.top(px(6. * (1. - progress)))
                    })
                    .opacity(progress)
                    .child(element);
                if visible.is_some() {
                    motion::reveal(
                        (ElementId::from("plugin-node-reveal"), reveal_path),
                        progress,
                        content,
                    )
                } else {
                    content.into_any_element()
                }
            }
            _ => element,
        })
    }

    fn render_element(
        &mut self,
        node: &UiNode,
        path: SharedString,
        stretch_height: bool,
    ) -> Option<AnyElement> {
        Some(match node {
            UiNode::ContextActions { .. } => self.context_actions.take()?.into_any_element(),
            UiNode::Chart(chart) => self.render_chart(node, &chart.data, path),
            UiNode::Vector(vector) => self.render_vector(node, vector, path),
            UiNode::Box { .. } => self.render_box(node, path, stretch_height),
            UiNode::Row { .. } | UiNode::Column { .. } => {
                self.render_stack(node, path, stretch_height)
            }
            UiNode::Card { .. } => self.render_card(node, path, stretch_height),
            UiNode::Section { .. } => self.render_section(node, path),
            UiNode::Grid { .. } => self.render_grid(node, path),
            UiNode::List { .. } => self.render_list(node, path),
            UiNode::Scroll { .. } => self.render_scroll(node, path),
            UiNode::Collapsible { .. } => self.render_collapsible(node, path),
            UiNode::Textarea { .. } => self.render_textarea(node, path),
            UiNode::DiffEditor(spec) => {
                // 每个插件每帧只挂载一次共享实体。无 key、富内容块和同时出现的第二个槽位用局部实例。
                let cache = self
                    .shared_diffs
                    .as_deref_mut()
                    .and_then(|shared| {
                        (spec.key.is_some() && shared.mounted.insert(path.clone()))
                            .then_some(&mut shared.editors)
                    })
                    .unwrap_or(&mut self.widgets.diffs);
                let diff = cache.entry(path).or_insert_with(|| {
                    let editor = self.cx.new(|cx| DiffView::new(spec, self.window, cx));
                    let plugin = self.plugin.to_owned();
                    let surface = Rc::new(Cell::new(self.slot));
                    let source = surface.clone();
                    let subscription =
                        self.cx
                            .subscribe(&editor, move |view, _, action: &DiffAction, cx| {
                                view.plugin_action(
                                    &plugin,
                                    &action.id,
                                    action.payload.clone(),
                                    source.get().origin(),
                                    |_| {},
                                    cx,
                                );
                            });
                    PluginDiff {
                        path: spec.path.clone(),
                        revision: spec.revision,
                        baseline: (!spec.read_only).then(|| spec.modified.clone()),
                        dirty_while_hidden: Cell::new(false),
                        editor,
                        surface,
                        _subscription: subscription,
                    }
                });
                // 共享槽位可能携带旧版本，只在 DiffView 接受新文档或保存确认时更新基线。
                let stale = matches!((spec.revision, diff.revision), (Some(next), Some(current)) if next < current);
                if !stale {
                    if diff.path != spec.path || diff.revision != spec.revision {
                        diff.path.clone_from(&spec.path);
                        diff.revision = spec.revision;
                        diff.baseline = (!spec.read_only || diff.baseline.is_some())
                            .then(|| spec.modified.clone());
                    } else if !spec.read_only && diff.baseline.is_none() {
                        diff.baseline = Some(diff.editor.read(self.cx).value(self.cx).to_string());
                    }
                }
                diff.dirty_while_hidden.set(false);
                diff.surface.set(self.slot);
                let editor = &diff.editor;
                editor.update(self.cx, |editor, cx| editor.sync(spec, self.window, cx));
                div()
                    .w_full()
                    .min_w_0()
                    .min_h_0()
                    .when(spec.grow || stretch_height, |el| el.flex_1())
                    .when(!(spec.grow || stretch_height), |el| el.h(px(320.)))
                    .child(editor.clone())
                    .into_any_element()
            }
            UiNode::ChatComposer(composer) => self.render_chat_composer(node, composer, path),
            UiNode::ChatMessage(message) => self.render_chat_message(message, path),
            UiNode::ChatTimeline(timeline) => self.render_chat_timeline(timeline, path),
            UiNode::Image { .. } => self.render_image(node, path),
            UiNode::Tabs {
                tabs, active_tab, ..
            } => self.tabs(path, tabs, active_tab.as_deref()),
            UiNode::Table { columns, rows, .. } => {
                render_table(path, columns, rows, self.cx).into_any_element()
            }
            UiNode::LogList { entries, .. } => {
                render_logs(path, entries.iter().cloned().map(Into::into), self.cx)
                    .into_any_element()
            }
            UiNode::Select {
                action_id,
                options,
                selected,
                placeholder,
                ..
            } => self.select(
                path,
                action_id,
                options,
                selected.as_deref(),
                placeholder.as_deref(),
            ),
            UiNode::Divider { .. }
            | UiNode::Spacer { .. }
            | UiNode::Text { .. }
            | UiNode::Badge { .. }
            | UiNode::Dot { .. }
            | UiNode::Icon { .. }
            | UiNode::Alert { .. }
            | UiNode::Avatar { .. }
            | UiNode::Spinner { .. }
            | UiNode::Skeleton { .. }
            | UiNode::Kbd { .. }
            | UiNode::Link { .. } => self.render_display(node, path),
            UiNode::Stat { .. }
            | UiNode::Progress { .. }
            | UiNode::KeyValue { .. }
            | UiNode::Code { .. }
            | UiNode::EmptyState { .. }
            | UiNode::Markdown { .. } => self.render_data(node, path),
            UiNode::Button { .. }
            | UiNode::Checkbox { .. }
            | UiNode::Input { .. }
            | UiNode::Switch { .. }
            | UiNode::Segmented { .. } => self.render_control(node, path),
            UiNode::TabStrip(strip) => self.tab_strip(strip, path),
            UiNode::ModelPicker { .. } => self.model_picker(node, path),
        })
    }

    fn compact(&self) -> bool {
        self.slot == Surface::Slot(PluginSlot::Popover)
    }

    fn default_gap(&self) -> f32 {
        if self.compact() {
            6.
        } else {
            8.
        }
    }

    fn render_children(&mut self, children: &[UiNode], path: &SharedString) -> Vec<AnyElement> {
        self.render_aligned_children(children, path, true)
    }

    fn render_surface_children(
        &mut self,
        children: &[UiNode],
        path: &SharedString,
        background: Option<Hsla>,
    ) -> Vec<AnyElement> {
        let foreground = self.primary_foreground;
        let inherited_background = self.surface_background;
        if let Some(background) = background {
            self.surface_background = inherited_background.blend(background);
        }
        if background.is_some_and(|color| color.a == 1.) {
            self.primary_foreground = self.frame.foreground;
        }
        let rendered = self.render_children(children, path);
        self.primary_foreground = foreground;
        self.surface_background = inherited_background;
        rendered
    }

    fn hover_parent(
        &mut self,
        node: &UiNode,
        container: Stateful<Div>,
        children: &[UiNode],
        path: &SharedString,
    ) -> Stateful<Div> {
        if style::interactive(node) || !children.iter().any(reveals_on_hover) {
            return container;
        }
        let state = motion::pointer_state(path.clone().into(), self.window, self.cx);
        container.on_hover(move |hovered, window, cx| {
            state.update(cx, |pointer, _| pointer.0 = *hovered);
            window.refresh();
        })
    }

    fn render_aligned_children(
        &mut self,
        children: &[UiNode],
        path: &SharedString,
        stretch_width: bool,
    ) -> Vec<AnyElement> {
        let previous = std::mem::replace(&mut self.stretch_width, stretch_width);
        let opacity = children.iter().any(reveals_on_hover).then(|| {
            let state = motion::pointer_state(path.clone().into(), self.window, self.cx);
            let over = state.read(self.cx).0;
            motion::presence(
                (ElementId::from("plugin-hover"), path.clone()),
                over,
                motion::HOVER,
                self.window,
                self.cx,
            )
            .progress
        });
        let children = children
            .iter()
            .enumerate()
            .filter_map(|(index, child)| {
                let element = self.node(child, format!("{path}/{index}").into(), false)?;
                Some(
                    if let Some(alpha) = opacity.filter(|_| reveals_on_hover(child)) {
                        div()
                            .min_w_0()
                            .opacity(alpha)
                            .when(alpha <= 0., |el| el.invisible())
                            .child(element)
                            .into_any_element()
                    } else {
                        element
                    },
                )
            })
            .collect();
        self.stretch_width = previous;
        children
    }

    fn container_interactions(&self, mut element: Stateful<Div>, node: &UiNode) -> Stateful<Div> {
        let (
            children,
            title,
            tooltip,
            drag_type,
            drag_payload,
            drop_accept,
            drop_action_id,
            drop_payload,
        ) = match node {
            UiNode::Box {
                children,
                tooltip,
                drag_type,
                drag_payload,
                drop_accept,
                drop_action_id,
                drop_payload,
                ..
            } => (
                children,
                None,
                tooltip,
                drag_type,
                drag_payload,
                drop_accept,
                drop_action_id,
                drop_payload,
            ),
            UiNode::Card {
                children,
                title,
                tooltip,
                drag_type,
                drag_payload,
                drop_accept,
                drop_action_id,
                drop_payload,
                ..
            } => (
                children,
                title.as_ref(),
                tooltip,
                drag_type,
                drag_payload,
                drop_accept,
                drop_action_id,
                drop_payload,
            ),
            _ => unreachable!(),
        };
        if let Some(tooltip) = tooltip.clone() {
            element =
                element.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx));
        }
        let Surface::Slot(slot) = self.slot else {
            return element;
        };
        if let Some((drag_type, drag_payload)) = drag_type.as_ref().zip(drag_payload.as_ref()) {
            fn first_text(node: &UiNode) -> Option<&String> {
                match node {
                    UiNode::Text { value, .. } if !value.trim().is_empty() => Some(value),
                    UiNode::Box { children, .. }
                    | UiNode::Row { children, .. }
                    | UiNode::Column { children, .. }
                    | UiNode::Card { children, .. } => children.iter().find_map(first_text),
                    _ => None,
                }
            }
            let preview_label =
                title
                    .or_else(|| children.iter().find_map(first_text))
                    .map(|text| {
                        text.lines()
                            .next()
                            .unwrap_or_default()
                            .chars()
                            .take(80)
                            .collect()
                    });
            element = element.on_drag(
                PluginDragPayload {
                    plugin_id: self.plugin.to_owned(),
                    slot,
                    drag_type: drag_type.clone(),
                    payload: drag_payload.clone(),
                    preview_label,
                },
                |drag, _, _, cx| cx.new(|_| PluginDragPreview(drag.preview_label.clone())),
            );
        }
        if let Some((accept, action)) = drop_accept.clone().zip(drop_action_id.clone()) {
            let plugin = self.plugin.to_owned();
            let drop_payload = drop_payload.clone().unwrap_or(Value::Null);
            let palette = Palette::current(self.cx);
            let accepts = {
                let plugin = plugin.clone();
                move |drag: &PluginDragPayload| {
                    drag.plugin_id == plugin && drag.slot == slot && drag.drag_type == accept
                }
            };
            element = element
                .can_drop({
                    let accepts = accepts.clone();
                    move |drag, _, _| {
                        drag.downcast_ref::<PluginDragPayload>()
                            .is_some_and(&accepts)
                    }
                })
                .drag_over::<PluginDragPayload>(move |style, drag, _, _| {
                    if accepts(drag) {
                        style
                            .border_1()
                            .border_color(palette.accent)
                            .bg(palette.accent.opacity(0.14))
                    } else {
                        style
                    }
                })
                .on_drop(
                    self.cx
                        .listener(move |view, drag: &PluginDragPayload, _, cx| {
                            cx.stop_propagation();
                            view.plugin_action(
                                &plugin,
                                &action,
                                json!({"drag": drag.payload, "drop": drop_payload}),
                                ("slot", Some(slot)),
                                |_| {},
                                cx,
                            );
                        }),
                );
        }
        element
    }

    #[inline(never)]
    fn render_box(
        &mut self,
        node: &UiNode,
        path: SharedString,
        stretch_height: bool,
    ) -> AnyElement {
        let UiNode::Box {
            children,
            direction,
            surface,
            padding,
            padding_x,
            padding_y,
            gap,
            radius,
            border,
            accent_bar,
            tone,
            align,
            justify,
            wrap,
            grow,
            fit_content,
            width,
            min_width,
            max_width,
            height,
            min_height,
            max_height,
            action_id,
            payload,
            right_panel_trigger,
            popover_trigger,
            ..
        } = node
        else {
            unreachable!()
        };
        let palette = Palette::current(self.cx);
        let default_gap = self.default_gap();
        let is_row = direction.as_deref() == Some("row");
        let is_primary = surface.as_deref() == Some("primary");
        let is_lane = surface.as_deref() == Some("lane");
        let lane_tone = is_lane
            .then(|| tone_color(tone.as_deref(), self.cx))
            .flatten();
        let background = if is_primary {
            Some(palette.accent)
        } else {
            surface_color(surface.as_deref(), palette).map(|bg| {
                lane_tone.map_or(bg, |tint| {
                    if palette.is_dark {
                        palette.canvas_bg.blend(tint.opacity(0.06))
                    } else {
                        bg.blend(tint.opacity(0.10))
                    }
                })
            })
        };
        let foreground = self.primary_foreground;
        let inherited_background = self.surface_background;
        if let Some(background) = background {
            self.surface_background = inherited_background.blend(background);
        }
        let mut local_foreground = None;
        if self.frame.foreground.is_some() {
            local_foreground = foreground;
        } else if is_primary {
            self.primary_foreground = Some(palette.accent_foreground);
            local_foreground = self.primary_foreground;
        } else if foreground.is_some() && background.is_some_and(|color| color.a == 1.) {
            self.primary_foreground = None;
            local_foreground = Some(palette.text_primary);
        }
        let rendered = self.render_aligned_children(
            children,
            &path,
            !is_row && !matches!(align.as_deref(), Some("start" | "center" | "end")),
        );
        self.primary_foreground = foreground;
        self.surface_background = inherited_background;
        let padding = spacing_px(padding.as_deref(), 0.);
        let padding_x = spacing_px(padding_x.as_deref(), f32::from(padding));
        let padding_y = spacing_px(padding_y.as_deref(), f32::from(padding));
        let radius = radius_px(
            radius.as_deref(),
            if is_lane { RADIUS_CONTROL } else { px(0.) },
        );
        let has_accent_bar = *accent_bar == Some(true);
        let fits_content = *fit_content == Some(true) && width.is_none();
        let mut container = if is_row { h_flex() } else { v_flex() }
            .id(path.clone())
            .debug_selector(|| "plugin-node:box".into())
            .min_w_0()
            .max_w_full()
            .gap(spacing_px(gap.as_deref(), default_gap))
            .px(padding_x)
            .py(padding_y)
            .when(has_accent_bar, |el| el.pl(padding_x + px(7.)))
            .rounded(radius)
            .when(is_row && *wrap == Some(true), |el| el.flex_wrap())
            .when(
                (stretch_height && height.is_none()) || *grow == Some(true),
                |el| {
                    el.flex_1()
                        .when(self.fixed_main || stretch_height, |el| el.min_h_0())
                },
            )
            .when(fits_content && self.stretch_width, |el| el.self_start())
            .when(
                !fits_content && width.is_none() && max_width.is_some(),
                |el| el.w_full(),
            )
            .when_some(*width, |el, w| el.w(px(w)).flex_shrink_0())
            .when_some(*min_width, |el, w| el.min_w(px(w)))
            .when_some(*max_width, |el, w| el.max_w(px(w)))
            .when_some(*height, |el, h| {
                el.h(px(h)).flex_shrink_0().overflow_hidden()
            })
            .when_some(*min_height, |el, h| el.min_h(px(h)))
            .when_some(*max_height, |el, h| el.max_h(px(h)))
            .when_some(background, |el, bg| el.bg(bg))
            .when_some(local_foreground, |el, color| el.text_color(color))
            .when(has_accent_bar, |el| {
                let color = tone_color(tone.as_deref(), self.cx).unwrap_or(if is_primary {
                    palette.accent_foreground
                } else {
                    palette.accent
                });
                el.relative().child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            let clip = ContentMask {
                                bounds: Bounds::new(
                                    bounds.origin,
                                    size(px(2.), bounds.size.height),
                                ),
                            };
                            let corners =
                                Corners::from(radius).clamp_radii_for_quad_size(bounds.size);
                            window.with_content_mask(Some(clip), |window| {
                                window.paint_quad(fill(bounds, color).corner_radii(corners));
                            });
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .when(border.unwrap_or(is_lane), |el| {
                el.border_1()
                    .border_color(lane_tone.map_or(palette.hairline, |c| c.opacity(0.22)))
            });
        container = apply_flex_alignment(container, align.as_deref(), justify.as_deref());
        if let Some(action) = action_id.clone() {
            let plugin = self.plugin.to_owned();
            let slot = self.slot;
            let payload = payload.clone().unwrap_or(Value::Null);
            let hover = background.map_or(palette.hover(), |bg| bg.blend(palette.hover()));
            container = if style::interactive(node) {
                container.cursor_pointer()
            } else {
                motion::interactive_surface(
                    container,
                    path.clone(),
                    background.unwrap_or_else(transparent_black),
                    hover,
                    self.window,
                    self.cx,
                )
            }
            .map(|el| self.slot.clickable(el))
            .on_click(self.cx.listener(move |view, _, _, cx| {
                cx.stop_propagation();
                view.plugin_action(&plugin, &action, payload.clone(), slot.origin(), |_| {}, cx);
            }));
        } else {
            container = self.hover_parent(node, container, children, &path);
        }
        let mut container = self
            .container_interactions(container, node)
            .map(|el| self.styled_node(el, node))
            .children(rendered)
            .into_any_element();
        if action_id.is_some() {
            if *right_panel_trigger {
                container = OverlayTrigger::wrap(container, self.right_panel_triggers);
            }
            if *popover_trigger {
                container = OverlayTrigger::wrap(container, self.popover_triggers);
            }
        }
        container
    }

    #[inline(never)]
    fn render_stack(
        &mut self,
        node: &UiNode,
        path: SharedString,
        stretch_height: bool,
    ) -> AnyElement {
        let default_gap = self.default_gap();
        match node {
            UiNode::Row {
                children,
                gap,
                align,
                justify,
                wrap,
                grow,
                ..
            } => {
                let rendered = self.render_aligned_children(children, &path, false);
                let mut container = h_flex()
                    .id(path.clone())
                    .min_w_0()
                    .max_w_full()
                    .gap(spacing_px(gap.as_deref(), default_gap))
                    .when(wrap.unwrap_or(true), |el| el.flex_wrap())
                    .when(stretch_height || *grow == Some(true), |el| {
                        el.flex_1()
                            .when(self.fixed_main || stretch_height, |el| el.min_h_0())
                    });
                container = apply_flex_alignment(container, align.as_deref(), justify.as_deref());
                self.hover_parent(node, container, children, &path)
                    .map(|el| self.styled_node(el, node))
                    .children(rendered)
                    .into_any_element()
            }
            UiNode::Column {
                children,
                gap,
                align,
                justify,
                grow,
                ..
            } => {
                let rendered = self.render_aligned_children(
                    children,
                    &path,
                    !matches!(align.as_deref(), Some("start" | "center" | "end")),
                );
                let mut container = v_flex()
                    .id(path.clone())
                    .min_w_0()
                    .max_w_full()
                    .gap(spacing_px(gap.as_deref(), default_gap))
                    .when(stretch_height || *grow == Some(true), |el| {
                        el.flex_1()
                            .when(self.fixed_main || stretch_height, |el| el.min_h_0())
                    });
                container = apply_flex_alignment(container, align.as_deref(), justify.as_deref());
                self.hover_parent(node, container, children, &path)
                    .map(|el| self.styled_node(el, node))
                    .children(rendered)
                    .into_any_element()
            }
            _ => unreachable!(),
        }
    }

    #[inline(never)]
    fn render_card(
        &mut self,
        node: &UiNode,
        path: SharedString,
        stretch_height: bool,
    ) -> AnyElement {
        let UiNode::Card {
            title,
            subtitle,
            surface,
            padding,
            border,
            height,
            action_id,
            payload,
            children,
            ..
        } = node
        else {
            unreachable!()
        };
        let palette = Palette::current(self.cx);
        let default_gap = self.default_gap();
        let bg = surface_color(Some(surface.as_deref().unwrap_or("surface")), palette);
        let rendered = self.render_surface_children(children, &path, bg);
        let theme = self.cx.theme();
        let pad = spacing_px(padding.as_deref(), if self.compact() { 8. } else { 12. });
        let mut card = v_flex()
            .id(path.clone())
            .min_w_0()
            .max_w_full()
            .when(stretch_height && height.is_none(), |el| {
                el.flex_1().min_h_0()
            })
            .when_some(*height, |el, h| {
                el.h(px(h)).flex_shrink_0().overflow_hidden()
            })
            .p(pad)
            .gap(px(default_gap))
            .rounded(RADIUS_CARD)
            .when_some(bg, |el, color| el.bg(color))
            .when(border.unwrap_or(true), |el| {
                el.border_1().border_color(palette.hairline)
            })
            .children(title.as_ref().map(|title| {
                Label::new(title.clone())
                    .when_some(self.frame.foreground, |el, c| el.text_color(c))
                    .text_sm()
                    .font_semibold()
            }))
            .children(subtitle.as_ref().map(|subtitle| {
                Label::new(subtitle.clone())
                    .text_xs()
                    .text_color(self.frame.foreground.unwrap_or(theme.muted_foreground))
            }));
        if let Some(action) = action_id.clone() {
            let plugin = self.plugin.to_owned();
            let slot = self.slot;
            let payload = payload.clone().unwrap_or(Value::Null);
            let hover = bg.map_or(palette.hover(), |bg| bg.blend(palette.hover()));
            card = if style::interactive(node) {
                card.cursor_pointer()
            } else {
                motion::interactive_surface(
                    card,
                    path.clone(),
                    bg.unwrap_or_else(transparent_black),
                    hover,
                    self.window,
                    self.cx,
                )
            }
            .map(|el| self.slot.clickable(el))
            .on_click(self.cx.listener(move |view, _, _, cx| {
                view.plugin_action(&plugin, &action, payload.clone(), slot.origin(), |_| {}, cx);
            }));
        } else {
            card = self.hover_parent(node, card, children, &path);
        }
        self.container_interactions(card, node)
            .map(|el| self.styled_node(el, node))
            .children(rendered)
            .into_any_element()
    }

    #[inline(never)]
    fn render_section(&mut self, node: &UiNode, path: SharedString) -> AnyElement {
        let UiNode::Section {
            title,
            surface,
            icon,
            badge,
            tone,
            padding,
            children,
            ..
        } = node
        else {
            unreachable!()
        };
        let palette = Palette::current(self.cx);
        let default_gap = self.default_gap();
        let bg = surface_color(surface.as_deref(), palette);
        let rendered = self.render_surface_children(children, &path, bg);
        let accent = tone_color(tone.as_deref(), self.cx);
        let pad = spacing_px(padding.as_deref(), if bg.is_some() { 10. } else { 0. });
        let header = h_flex()
            .items_center()
            .gap_1p5()
            .when(icon.as_deref() == Some("dot"), |row| {
                row.child(
                    div()
                        .size(px(7.))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(accent.unwrap_or(palette.text_secondary)),
                )
            })
            .when(icon.as_deref() != Some("dot"), |row| {
                row.children(icon.as_deref().and_then(surfaces::plugin_icon).map(|i| {
                    Icon::new(i)
                        .size(px(13.))
                        .flex_shrink_0()
                        .text_color(accent.unwrap_or(palette.text_secondary))
                }))
            })
            .child(
                Label::new(title.clone())
                    .when_some(self.frame.foreground, |el, c| el.text_color(c))
                    .text_sm()
                    .font_semibold()
                    .min_w_0()
                    .truncate(),
            )
            .children(badge.as_ref().map(|b| {
                Label::new(b.clone())
                    .text_xs()
                    .text_color(palette.text_secondary)
            }));
        v_flex()
            .id(path.clone())
            .map(|el| self.hover_parent(node, el, children, &path))
            .min_w_0()
            .max_w_full()
            .when(bg.is_none(), |el| el.pt_1())
            .when_some(bg, |el, color| el.bg(color).rounded(RADIUS_CARD))
            .p(pad)
            .gap(px(default_gap))
            .map(|el| self.styled_node(el, node))
            .child(header)
            .children(rendered)
            .into_any_element()
    }

    #[inline(never)]
    fn render_grid(&mut self, node: &UiNode, path: SharedString) -> AnyElement {
        let UiNode::Grid {
            columns,
            children,
            gap,
            min_column_width,
            grow,
            ..
        } = node
        else {
            unreachable!()
        };
        let grow = *grow == Some(true);
        let rendered = children
            .iter()
            .enumerate()
            .filter_map(|(index, node)| self.node(node, format!("{path}/{index}").into(), grow))
            .collect::<Vec<_>>();
        let columns = usize::from(*columns);
        let grid_gap = node
            .node_style()
            .and_then(|s| s.gap)
            .map_or_else(|| spacing_px(gap.as_deref(), 10.), |n| px(n.0));
        let min_w = min_column_width.unwrap_or(84.).max(40.);
        let mut iter = rendered.into_iter();
        let mut rows = Vec::new();
        let mut row_idx = 0usize;
        loop {
            let chunk: Vec<AnyElement> = iter.by_ref().take(columns).collect();
            if chunk.is_empty() {
                break;
            }
            rows.push(
                h_flex()
                    .id(row_idx)
                    .items_stretch()
                    .when(grow, |row| row.flex_1().min_h_0())
                    .when(!grow, |row| row.flex_wrap())
                    .w_full()
                    .gap(grid_gap)
                    .children(chunk.into_iter().map(|el| {
                        v_flex()
                            .flex_1()
                            .min_w(px(min_w))
                            .max_w_full()
                            .when(grow, |column| column.h_full().min_h_0())
                            .child(el)
                    })),
            );
            row_idx += 1;
        }
        v_flex()
            .id(path.clone())
            .debug_selector(|| "plugin-node:grid".into())
            .w_full()
            .min_w_0()
            .gap(grid_gap)
            .when(grow, |grid| grid.flex_1().min_h_0().h_full())
            .map(|el| self.styled_node(el, node))
            .children(rows)
            .into_any_element()
    }

    #[inline(never)]
    fn render_list(&mut self, node: &UiNode, path: SharedString) -> AnyElement {
        let UiNode::List { items, .. } = node else {
            unreachable!()
        };
        let palette = Palette::current(self.cx);
        v_flex()
            .id(path.clone())
            .debug_selector(|| "plugin-node:list".into())
            .gap(px(2.))
            .children(items.iter().map(|item| {
                let plugin = self.plugin.to_owned();
                let slot = self.slot;
                let payload = item.payload.clone().unwrap_or(Value::Null);
                let item_tone = tone_color(item.tone.as_deref(), self.cx);
                let is_dot = item.icon.as_deref() == Some("dot");
                h_flex()
                    .id(SharedString::from(item.id.clone()))
                    .items_center()
                    .px_2()
                    .py_1p5()
                    .gap_2()
                    .rounded(RADIUS_CONTROL)
                    .when(item.selected, |row| row.bg(palette.selection()))
                    .when(is_dot, |row| {
                        row.child(
                            div()
                                .size(px(6.))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(item_tone.unwrap_or(palette.text_secondary)),
                        )
                    })
                    .when(!is_dot, |row| {
                        row.children(item.icon.as_deref().and_then(surfaces::plugin_icon).map(
                            |icon| {
                                Icon::new(icon)
                                    .size(px(14.))
                                    .flex_shrink_0()
                                    .text_color(item_tone.unwrap_or(palette.text_secondary))
                            },
                        ))
                    })
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .child(Label::new(item.title.clone()).text_sm().truncate())
                            .children(item.subtitle.as_ref().map(|text| {
                                Label::new(text.clone())
                                    .text_xs()
                                    .truncate()
                                    .text_color(palette.text_secondary)
                            })),
                    )
                    .children(item.badge.as_ref().map(|b| {
                        let chip = pill(b.clone(), self.cx);
                        if let Some(color) = item_tone {
                            chip.bg(color.opacity(0.09))
                        } else {
                            chip
                        }
                    }))
                    .when_some(item.action_id.clone(), |row, action| {
                        let idle = if item.selected {
                            palette.selection()
                        } else {
                            transparent_black()
                        };
                        motion::interactive_surface(
                            row,
                            (
                                ElementId::from(path.clone()),
                                SharedString::from(item.id.clone()),
                            ),
                            idle,
                            idle.blend(palette.hover()),
                            self.window,
                            self.cx,
                        )
                        .map(|el| self.slot.clickable(el))
                        .on_click(self.cx.listener(
                            move |view, _, _, cx| {
                                view.plugin_action(
                                    &plugin,
                                    &action,
                                    payload.clone(),
                                    slot.origin(),
                                    |_| {},
                                    cx,
                                )
                            },
                        ))
                    })
            }))
            .into_any_element()
    }

    #[inline(never)]
    fn render_scroll(&mut self, node: &UiNode, path: SharedString) -> AnyElement {
        let UiNode::Scroll {
            direction,
            max_height,
            grow,
            stick_to_bottom,
            children,
            ..
        } = node
        else {
            unreachable!()
        };
        let rendered = self.render_children(children, &path);
        let horizontal = direction.as_deref() == Some("horizontal");
        let mut layout = if horizontal { h_flex() } else { v_flex() };
        let handle = if !horizontal && *stick_to_bottom == Some(true) {
            let viewport = self.widgets.scrolls.entry(path.clone()).or_insert_with(|| {
                crate::ui::chat::timeline::ChatViewport::new(
                    super::reading_position::ReadingAnchor::Latest,
                )
            });
            layout = viewport.follow_scroll(layout);
            Some(viewport.timeline_scroll.clone())
        } else {
            self.widgets.scrolls.remove(&path);
            (self.slot == Surface::Slot(PluginSlot::RightPanel)).then(|| {
                self.widgets
                    .panel_scrolls
                    .entry(path.clone())
                    .or_default()
                    .clone()
            })
        };
        let layout = layout.id(path);
        let layout = if horizontal {
            layout.overflow_x_scroll()
        } else {
            layout.overflow_y_scroll()
        };
        layout
            .debug_selector(|| "plugin-node:scroll".into())
            .min_w_0()
            .min_h_0()
            .when(*grow == Some(true), |el| el.flex_1())
            .when_some(*max_height, |el, h| el.max_h(px(h)))
            .when_some(handle, |el, handle| el.track_scroll(&handle))
            .children(rendered)
            .into_any_element()
    }

    #[inline(never)]
    fn render_collapsible(&mut self, node: &UiNode, path: SharedString) -> AnyElement {
        let UiNode::Collapsible {
            title,
            badge,
            default_open,
            tone,
            icon,
            children,
            ..
        } = node
        else {
            unreachable!()
        };
        let open = self
            .widgets
            .expanded
            .get(&path)
            .copied()
            .unwrap_or(*default_open);
        let amount = base::motion::spring(
            ("plugin-collapsible", path.clone()),
            if open { 1. } else { 0. },
            self.cx.theme().motion_tokens().spring_control,
            self.window,
            self.cx,
        );
        let reveal = (open || amount > 0.001).then(|| {
            let children = self.render_children(children, &path);
            motion::reveal(
                (ElementId::from("plugin-collapsible-reveal"), path.clone()),
                amount,
                v_flex().gap_1().children(children),
            )
        });
        let palette = Palette::current(self.cx);
        let plugin = self.plugin.to_owned();
        let slot = self.slot;
        let control = path.clone();
        let accent = tone_color(tone.as_deref(), self.cx);
        let button = Button::new("toggle")
            .ghost()
            .small()
            .accessibility_label(title.clone())
            .toggled(open)
            .child(
                motion::chevron(
                    (ElementId::from("plugin-collapsible-chevron"), path.clone()),
                    open,
                    self.window,
                    self.cx,
                )
                .size(px(13.)),
            )
            .child(Label::new(title.clone()).text_sm())
            .on_click(self.cx.listener(move |view, _, _, cx| {
                if let Some(widgets) = view.plugins.widgets_mut(&plugin, slot) {
                    widgets.expanded.insert(control.clone(), !open);
                    cx.notify();
                }
            }));
        v_flex()
            .id(path)
            .debug_selector(|| "plugin-node:collapsible".into())
            .gap_1()
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .when(icon.as_deref() == Some("dot"), |row| {
                        row.child(
                            div()
                                .size(px(6.))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(accent.unwrap_or(palette.text_secondary)),
                        )
                    })
                    .when(icon.as_deref() != Some("dot"), |row| {
                        row.children(icon.as_deref().and_then(surfaces::plugin_icon).map(|i| {
                            Icon::new(i)
                                .size(px(13.))
                                .flex_shrink_0()
                                .text_color(accent.unwrap_or(palette.text_secondary))
                        }))
                    })
                    .child(button)
                    .children(badge.as_ref().map(|b| pill(b.clone(), self.cx))),
            )
            .children(reveal)
            .into_any_element()
    }

    #[inline(never)]
    fn render_textarea(&mut self, node: &UiNode, path: SharedString) -> AnyElement {
        let (label, borderless) = match node {
            UiNode::Textarea {
                label, borderless, ..
            } => (label.as_ref(), *borderless == Some(true)),
            UiNode::ChatComposer(_) => (None, true),
            _ => unreachable!(),
        };
        let (UiNode::Textarea {
            value,
            action_id,
            placeholder,
            rows,
            max_rows,
            submit_on_enter,
            emit_on_change,
            allow_images,
            revision,
            completions,
            ..
        }
        | UiNode::ChatComposer(tether_plugins::ui::ChatComposer {
            value,
            action_id,
            placeholder,
            rows,
            max_rows,
            submit_on_enter,
            emit_on_change,
            allow_images,
            revision,
            completions,
            ..
        })) = node
        else {
            unreachable!()
        };
        let rows = usize::from(rows.unwrap_or(3).max(1));
        let max_rows = max_rows.map_or(rows, usize::from).max(rows);
        let submit_on_enter = submit_on_enter.unwrap_or(false);
        let emit_on_change = emit_on_change.unwrap_or(true);
        let allow_images = *allow_images == Some(true);
        let placeholder = placeholder.as_deref().unwrap_or_default();
        let input = self
            .widgets
            .textareas
            .entry(path.clone())
            .or_insert_with(|| {
                let state = self.cx.new(|cx| {
                    TextareaState::new(self.window, cx)
                        .auto_grow(rows, max_rows)
                        .submit_on_enter(submit_on_enter)
                        .placeholder(placeholder.to_owned())
                        .default_value(value.clone())
                });
                let plugin = self.plugin.to_owned();
                let slot = self.slot;
                let input_path = path.clone();
                let subscription = self.cx.subscribe_in(
                    &state,
                    self.window,
                    move |view, input, event, window, cx| {
                        let Some(textarea) = view
                            .plugins
                            .widgets_mut(&plugin, slot)
                            .and_then(|widgets| widgets.textareas.get_mut(&input_path))
                        else {
                            return;
                        };
                        if textarea.completions.is_some() && matches!(event, InputEvent::Change) {
                            cx.notify();
                        }
                        let submit = match event {
                            InputEvent::PressEnter { secondary, shift }
                                if textarea.submit_on_enter && (*secondary || !shift) =>
                            {
                                true
                            }
                            InputEvent::PressEnter {
                                secondary: true, ..
                            } => false,
                            InputEvent::Change if textarea.emit_on_change => false,
                            _ => return,
                        };
                        if input.update(cx, |input, cx| {
                            input.marked_text_range(window, cx).is_some()
                        }) {
                            return;
                        }
                        let action = textarea.action.clone();
                        let value = input.read(cx).value();
                        if submit {
                            if textarea.allow_images
                                && textarea.attachments.is_empty()
                                && value.trim().is_empty()
                            {
                                return;
                            }
                            let textareas = (!textarea.attachments.is_empty())
                                .then(|| {
                                    images::TextareaSubmission::new(
                                        &plugin,
                                        slot,
                                        input_path.clone(),
                                        textarea,
                                        None,
                                    )
                                })
                                .into_iter()
                                .collect();
                            view.plugin_submit_with_images(
                                plugin.clone(),
                                action,
                                json!({"value": value.as_str(), "trigger": "submit"}),
                                textareas,
                                slot,
                                window,
                                cx,
                            );
                        } else {
                            if matches!(event, InputEvent::Change) {
                                if textarea.pending_echoes.len() == MAX_PENDING_TEXTAREA_ECHOES {
                                    textarea.pending_echoes.pop_front();
                                }
                                textarea.pending_echoes.push_back(value.clone());
                            }
                            view.plugin_action(
                                &plugin,
                                &action,
                                json!({"value": value.as_str()}),
                                slot.origin(),
                                |_| {},
                                cx,
                            );
                        }
                    },
                );
                let focus = state.read(self.cx).focus_handle(self.cx);
                PluginTextarea {
                    _focus_observers: [
                        self.cx
                            .on_focus(&focus, self.window, |_, _, cx| cx.notify()),
                        self.cx.on_blur(&focus, self.window, |_, _, cx| cx.notify()),
                    ],
                    rows,
                    max_rows,
                    placeholder: placeholder.to_owned(),
                    state,
                    action: action_id.clone(),
                    declared: value.clone(),
                    revision: *revision,
                    pending_echoes: VecDeque::new(),
                    submit_on_enter,
                    emit_on_change,
                    allow_images,
                    attachments: Vec::new(),
                    submitted_images: Rc::default(),
                    completions: None,
                    _subscription: subscription,
                }
            });
        if input.rows != rows || input.max_rows != max_rows {
            input.rows = rows;
            input.max_rows = max_rows;
            input.state.update(self.cx, |state, cx| {
                state.set_auto_grow(rows, max_rows, cx);
            });
        }
        if input.placeholder != placeholder {
            input.placeholder = placeholder.to_owned();
            input.state.update(self.cx, |state, cx| {
                state.set_placeholder(placeholder.to_owned(), self.window, cx);
            });
        }
        if input.submit_on_enter != submit_on_enter {
            input.submit_on_enter = submit_on_enter;
            input.state.update(self.cx, |state, cx| {
                state.set_submit_on_enter(submit_on_enter, cx);
            });
        }
        let revision_changed = input.revision != *revision;
        if !allow_images || revision_changed {
            let submitted = std::mem::take(&mut input.submitted_images);
            if allow_images
                && input.action == *action_id
                && value.is_empty()
                && !submitted.is_empty()
            {
                // 同一输入框提交后的空值回显只确认这批图片，保留编码或等待回显期间新增的草稿。
                input.attachments.retain(|image| {
                    !submitted
                        .iter()
                        .any(|sent| sent.ptr_eq(&Arc::downgrade(image)))
                });
            } else {
                input.attachments.clear();
            }
        }
        input.action.clone_from(action_id);
        input.emit_on_change = emit_on_change;
        input.allow_images = allow_images;
        if !emit_on_change {
            input.pending_echoes.clear();
        }
        if revision_changed || input.declared != *value {
            let echo = if revision_changed {
                None
            } else {
                input
                    .pending_echoes
                    .iter()
                    .position(|sent| sent.as_str() == value)
            };
            if let Some(index) = echo {
                input.pending_echoes.drain(..=index);
            } else {
                input.pending_echoes.clear();
                if revision_changed || input.state.read(self.cx).value().as_str() != value {
                    input.state.update(self.cx, |state, cx| {
                        state.set_value(value.clone(), self.window, cx);
                        if matches!(node, UiNode::ChatComposer(_)) {
                            let end = state.text().len();
                            state.set_selected_range(end..end, cx);
                        }
                    });
                }
            }
            input.declared.clone_from(value);
            input.revision = *revision;
        }
        let textarea = if matches!(node, UiNode::ChatComposer(_)) {
            super::chat::composer::editor(&input.state)
        } else {
            Textarea::new(&input.state)
                .w_full()
                .when(borderless, |el| el.appearance(false).bordered(false))
        };
        let field = v_flex()
            .id(path.clone())
            .debug_selector(|| "plugin-node:textarea".into())
            .when(submit_on_enter, |field| {
                field.on_action(|action: &Enter, _, cx| {
                    if action.secondary || !action.shift {
                        // Textarea 已发出提交事件，消费按键以避免系统再插入换行。
                        cx.stop_propagation();
                    }
                })
            })
            .children(label.cloned().map(Label::new))
            .when(allow_images, |field| {
                let target = images::TextareaTarget::new(self.plugin, self.slot, path, input);
                let focus = input.state.read(self.cx).focus_handle(self.cx);
                let palette = Palette::current(self.cx);
                field
                    .capture_action({
                        let target = target.clone();
                        self.cx.listener(move |view, _: &Paste, window, cx| {
                            if focus.is_focused(window) {
                                let sources = attachments::from_clipboard(cx);
                                if !sources.is_empty() {
                                    cx.stop_propagation();
                                    view.import_plugin_images(target.clone(), sources, window, cx);
                                }
                            }
                        })
                    })
                    .drag_over::<ExternalPaths>(move |style, _, _, _| {
                        style.bg(palette.accent.opacity(0.09))
                    })
                    .on_drop({
                        let target = target.clone();
                        self.cx
                            .listener(move |view, paths: &ExternalPaths, window, cx| {
                                cx.stop_propagation();
                                view.import_plugin_images(
                                    target.clone(),
                                    paths
                                        .paths()
                                        .iter()
                                        .cloned()
                                        .map(AttachmentSource::File)
                                        .collect(),
                                    window,
                                    cx,
                                );
                            })
                    })
                    .children((!input.attachments.is_empty()).then(|| {
                        images::textarea_thumbnails(&input.attachments, target, palette, self.cx)
                    }))
            });
        let Some(triggers) = completions.as_ref().filter(|triggers| !triggers.is_empty()) else {
            input.completions = None;
            return field.child(textarea).into_any_element();
        };
        let completions = input
            .completions
            .get_or_insert_with(|| PluginTextareaCompletions {
                menu: Rc::default(),
                _observer: self.cx.observe(&input.state, |_, _, cx| cx.notify()),
            });
        let dispatch = {
            let state = input.state.clone();
            let menu = completions.menu.clone();
            let view = self.cx.weak_entity();
            move |action, window: &mut Window, cx: &mut App| {
                if menu.borrow_mut().act(action, &state, window, cx) {
                    cx.stop_propagation();
                    let _ = view.update(cx, |_, cx| cx.notify());
                }
            }
        };
        let popup = {
            let mut menu = completions.menu.borrow_mut();
            if menu.triggers != *triggers {
                menu.triggers.clone_from(triggers);
                menu.token = None;
            }
            menu.refresh(&input.state, self.window, self.cx);
            menu.popup(
                self.window,
                self.cx,
                self.markdown_workspace,
                (self.slot == Surface::Slot(PluginSlot::Popover))
                    .then(|| self.popover_triggers.clone()),
                dispatch.clone(),
            )
        };
        field
            .key_context(PLUGIN_COMPLETION_CONTEXT)
            .capture_action({
                let dispatch = dispatch.clone();
                move |_: &MoveUp, window, cx| dispatch(PluginCompletionAction::MoveUp, window, cx)
            })
            .capture_action({
                let dispatch = dispatch.clone();
                move |_: &MoveDown, window, cx| {
                    dispatch(PluginCompletionAction::MoveDown, window, cx)
                }
            })
            .capture_action({
                let dispatch = dispatch.clone();
                move |_: &Escape, window, cx| dispatch(PluginCompletionAction::Dismiss, window, cx)
            })
            .capture_action({
                let dispatch = dispatch.clone();
                move |action: &Enter, window, cx| {
                    if !action.shift && !action.secondary {
                        dispatch(PluginCompletionAction::Accept(None), window, cx);
                    }
                }
            })
            .capture_action(move |_: &IndentInline, window, cx| {
                dispatch(PluginCompletionAction::Accept(None), window, cx);
            })
            .child(div().relative().w_full().child(textarea).children(popup))
            .into_any_element()
    }

    #[inline(never)]
    fn render_display(&mut self, node: &UiNode, path: SharedString) -> AnyElement {
        let theme = self.cx.theme();
        let palette = Palette::current(self.cx);
        match node {
            UiNode::Divider { orientation, .. } => div()
                .id(path)
                .debug_selector(|| "plugin-node:divider".into())
                .when_else(
                    orientation.as_deref() == Some("vertical"),
                    |el| el.w(px(1.)).self_stretch().flex_shrink_0(),
                    |el| el.w_full().h(px(1.)),
                )
                .bg(theme.border)
                .into_any_element(),
            UiNode::Spacer { size, .. } => {
                if size.as_deref() == Some("flex") {
                    div().id(path).flex_1().into_any_element()
                } else {
                    div()
                        .id(path)
                        .flex_shrink_0()
                        .size(px(match size.as_deref() {
                            Some("xs") => 4.,
                            Some("md") => 12.,
                            Some("lg") => 20.,
                            _ => 8.,
                        }))
                        .into_any_element()
                }
            }
            UiNode::Text {
                value,
                tone,
                style,
                truncate,
                max_lines,
                align,
                selectable,
                shimmer,
                ..
            } => {
                let mut text = StyleRefinement::default().min_w_0().max_w_full();
                // Stretch the text leaf to the label's resolved width so GPUI
                // can measure the ellipsis after the surrounding row shrinks.
                if *truncate == Some(true) && max_lines.is_none() {
                    text = text.flex().flex_col().truncate();
                }
                text = match align.as_deref() {
                    Some("center") => text.text_center(),
                    Some("right") => text.text_right(),
                    _ => text,
                };
                let color = tone_color(tone.as_deref(), self.cx).or(self.primary_foreground);
                if let Some(color) = color {
                    text = text.text_color(color);
                }
                let (mut style, line_height) = match style.as_deref() {
                    Some("heading") => (text.text_size(px(18.)).font_semibold(), 24.),
                    Some("title") => (text.text_base().font_semibold(), 24.),
                    Some("label") => (text.text_sm().font_medium(), 20.),
                    Some("caption") => (text.text_xs(), 16.),
                    Some("mono") => (
                        text.text_xs().font_family(theme.mono_font_family.clone()),
                        16.,
                    ),
                    _ => (text.text_sm(), 20.),
                };
                if let Some(lines) = *max_lines {
                    let lines = lines.max(1);
                    style = style
                        .whitespace_normal()
                        .line_height(px(line_height))
                        .max_h(px(f32::from(lines) * line_height))
                        .line_clamp(usize::from(lines));
                }
                if *selectable == Some(true) {
                    // 点击文字时接过输入框的焦点，让复制动作沿当前槽位的焦点树派发。
                    div()
                        .id(path.clone())
                        .focusable()
                        .when(!value.is_empty(), |text| {
                            text.role(Role::Label).aria_value(value.clone())
                        })
                        .line_height(rems(1.25))
                        .text_color(theme.foreground)
                        .when(base::LayoutDirection::global(self.cx).is_rtl(), |text| {
                            text.text_start(self.cx)
                        })
                        .refine_style(&style)
                        .when(max_lines.is_some(), |text| text.text_ellipsis())
                        .map(|el| self.styled_node(el, node))
                        .child(SelectableText::new("selectable-text", value.clone()))
                        .test_text(value.clone())
                        .into_any_element()
                } else if node.node_style().is_some() {
                    let mut el = self.styled_node(
                        div()
                            .id(path.clone())
                            .line_height(rems(1.25))
                            .text_color(theme.foreground)
                            .refine_style(&style),
                        node,
                    );
                    if *shimmer == Some(true) {
                        let fg = el.text_style().color.unwrap_or(palette.text_primary);
                        let text = StyleRefinement {
                            text: el.text_style().clone(),
                            ..Default::default()
                        };
                        el.child(motion::shimmer_text(
                            path.clone(),
                            value.clone().into(),
                            text,
                            fg,
                            self.cx,
                        ))
                        .into_any_element()
                    } else {
                        el.role(Role::Label)
                            .aria_value(value.clone())
                            .child(value.clone())
                            .test_text(value.clone())
                            .into_any_element()
                    }
                } else if *shimmer == Some(true) {
                    motion::shimmer_text(
                        path.clone(),
                        value.clone().into(),
                        style,
                        color.unwrap_or(theme.foreground),
                        self.cx,
                    )
                } else {
                    Label::new(value.clone())
                        .id(path.clone())
                        .refine_style(&style)
                        .into_any_element()
                }
            }
            UiNode::Badge {
                label,
                tone,
                icon,
                dot,
                pulse,
                action_id,
                payload,
                tooltip,
                ..
            } => {
                let fg = self.primary_foreground.unwrap_or(palette.text_primary);
                let color = self
                    .primary_foreground
                    .or_else(|| tone_color(tone.as_deref(), self.cx));
                let mark = color.unwrap_or(palette.text_secondary);
                let tint = color.unwrap_or(fg);
                let mut badge = h_flex()
                    .id(path.clone())
                    .max_w_full()
                    .min_w_0()
                    .self_start()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(21.))
                    .rounded(RADIUS_CONTROL)
                    .bg(tint.opacity(0.09))
                    .text_color(fg)
                    .when(*dot == Some(true) || *pulse == Some(true), |row| {
                        let dot =
                            move || div().size(px(6.)).rounded_full().flex_shrink_0().bg(mark);
                        if *pulse == Some(true) {
                            row.child(motion::pulse("badge-dot", dot, self.cx))
                        } else {
                            row.child(dot())
                        }
                    })
                    .children(icon.as_deref().and_then(surfaces::plugin_icon).map(|icon| {
                        Icon::new(icon)
                            .size(px(12.))
                            .flex_shrink_0()
                            .text_color(mark)
                    }))
                    .map(|el| self.styled_node(el, node));
                let fg = badge.text_style().color.unwrap_or(fg);
                badge = badge.child(
                    Label::new(label.clone())
                        .text_xs()
                        .text_color(fg)
                        .min_w_0()
                        .truncate(),
                );
                if let Some(action) = action_id.clone() {
                    let plugin = self.plugin.to_owned();
                    let origin = self.slot.origin();
                    let payload = payload.clone().unwrap_or(Value::Null);
                    badge = if style::interactive(node)
                        || node
                            .node_style()
                            .is_some_and(|s| s.bg.is_some() || s.gradient.is_some())
                    {
                        badge.cursor_pointer()
                    } else {
                        motion::interactive_surface(
                            badge,
                            path.clone(),
                            tint.opacity(0.09),
                            tint.opacity(0.14),
                            self.window,
                            self.cx,
                        )
                    }
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .map(|el| self.slot.clickable(el))
                    .on_click(self.cx.listener(move |view, _, _, cx| {
                        cx.stop_propagation();
                        view.plugin_action(&plugin, &action, payload.clone(), origin, |_| {}, cx);
                    }));
                }
                badge
                    .when_some(
                        tooltip
                            .clone()
                            .or_else(|| action_id.as_ref().map(|_| label.clone())),
                        |badge, tip| {
                            badge.tooltip(move |window, cx| {
                                Tooltip::new(tip.clone()).build(window, cx)
                            })
                        },
                    )
                    .into_any_element()
            }
            UiNode::Dot {
                tone, size, pulse, ..
            } => {
                let diameter = size.unwrap_or(7.).clamp(4., 18.);
                let color = tone_color(tone.as_deref(), self.cx).unwrap_or(palette.text_secondary);
                let dot = move || {
                    div()
                        .debug_selector(|| "plugin-node:dot".into())
                        .size(px(diameter))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(color)
                };
                if *pulse == Some(true) {
                    motion::pulse(path, dot, self.cx)
                } else {
                    dot().id(path).into_any_element()
                }
            }
            UiNode::Icon {
                name, tone, size, ..
            } => {
                let size = px(size.unwrap_or(14.).clamp(10., 32.));
                let icon = if let Some(id) = name.strip_prefix("runner:") {
                    super::model_picker::runner_icon(self.console, id, size, self.cx)
                } else {
                    Icon::new(surfaces::plugin_icon(name).unwrap_or(AppIcon::Blocks))
                        .size(size)
                        .text_color(
                            tone_color(tone.as_deref(), self.cx)
                                .or(self.primary_foreground)
                                .unwrap_or(palette.text_secondary),
                        )
                        .into_any_element()
                };
                div()
                    .id(path)
                    .debug_selector(|| "plugin-node:icon".into())
                    .flex_shrink_0()
                    .child(icon)
                    .into_any_element()
            }
            UiNode::Alert {
                message,
                title,
                tone,
                banner,
                ..
            } => {
                let mut alert = match tone.as_deref() {
                    Some("success") => Alert::success(path.clone(), message.clone()),
                    Some("warning") => Alert::warning(path.clone(), message.clone()),
                    Some("danger" | "error") => Alert::error(path.clone(), message.clone()),
                    _ => Alert::info(path.clone(), message.clone()),
                };
                if let Some(title) = title.clone() {
                    alert = alert.title(title);
                }
                if *banner == Some(true) {
                    alert = alert.banner();
                }
                div()
                    .debug_selector(|| "plugin-node:alert".into())
                    .w_full()
                    .min_w_0()
                    .child(alert)
                    .into_any_element()
            }
            UiNode::Avatar {
                name,
                size,
                overlap,
                tone,
                shape,
                src,
                seed,
                variant,
                ..
            } => {
                let tint = tone_color(tone.as_deref(), self.cx);
                let size = size.unwrap_or(AvatarSize::Sm);
                let (diameter, text_size, margin) = match size {
                    AvatarSize::Xs => (if tint.is_some() { 20 } else { 16 }, 9.5, -2.),
                    AvatarSize::Sm => (if tint.is_some() { 28 } else { 24 }, 11.5, -4.),
                    AvatarSize::Md => (48, 14., -4.),
                    AvatarSize::Lg => (80, 30., -6.),
                    AvatarSize::Pixels(n) => {
                        (n, (f32::from(n) * 0.4).max(9.), -f32::from(n) * 0.12)
                    }
                };
                let radius = super::avatar::radius(shape.unwrap_or(AvatarShape::Circle), diameter);
                let wrapper = div()
                    .id(path)
                    .debug_selector(|| "plugin-node:avatar".into())
                    .flex_shrink_0()
                    .rounded(radius);
                let small = diameter <= 22;
                let initials = super::avatar::initials(name, small);
                // 旧无色调节点保留组件库的姓名配色、边框和命名尺寸。
                if tint.is_none()
                    && shape.is_none()
                    && seed.is_none()
                    && src.is_none()
                    && !matches!(size, AvatarSize::Pixels(_))
                {
                    let mut avatar = Avatar::new();
                    if size != AvatarSize::Xs {
                        avatar = avatar.name(name.clone());
                    } else if !initials.is_empty() {
                        avatar = avatar.name(initials);
                    }
                    let avatar = match size {
                        AvatarSize::Xs => avatar.xsmall(),
                        AvatarSize::Lg => avatar.large(),
                        AvatarSize::Md => avatar,
                        _ => avatar.small(),
                    };
                    return wrapper
                        .overflow_hidden()
                        .when(*overlap == Some(true), |el| el.ml(px(-2.)))
                        .child(avatar)
                        .into_any_element();
                }
                let color = tint.unwrap_or(palette.accent);
                let foreground = if !palette.is_dark
                    && matches!(
                        tone.as_deref(),
                        Some("bot" | "brain" | "warning" | "danger")
                    ) {
                    Hsla { l: 0.34, ..color }
                } else {
                    color
                };
                wrapper
                    .role(Role::Image)
                    .aria_label(name.clone())
                    .size(px(f32::from(diameter)))
                    .relative()
                    .when(*overlap == Some(true), |el| {
                        let inset = px(-1.5);
                        el.ml(px(margin)).child(
                            div()
                                .absolute()
                                .top(inset)
                                .bottom(inset)
                                .left(inset)
                                .right(inset)
                                .rounded(radius - inset)
                                .bg(self.surface_background),
                        )
                    })
                    .child(super::avatar::portrait(
                        src.as_deref(),
                        self.markdown_workspace,
                        seed.as_deref(),
                        *variant,
                        radius,
                        move || {
                            h_flex()
                                .size_full()
                                .justify_center()
                                .rounded(radius)
                                .bg(color.opacity(0.18))
                                .text_color(foreground)
                                .text_size(px(text_size))
                                .font_semibold()
                                .when_else(
                                    initials.is_empty(),
                                    |el| el.child(Icon::new(IconName::User).size(px(text_size))),
                                    |el| el.child(initials.clone()),
                                )
                                .into_any_element()
                        },
                    ))
                    .into_any_element()
            }
            UiNode::Skeleton {
                width,
                height,
                radius,
                lines,
                secondary,
                ..
            } => {
                let lines = lines.map_or(1, std::num::NonZeroU8::get);
                let color = if *secondary == Some(true) {
                    palette.soft_bg
                } else {
                    palette.inset_bg
                };
                let (width, height, radius) = (*width, *height, *radius);
                let skeleton = move || {
                    v_flex()
                        .debug_selector(|| "plugin-node:skeleton".into())
                        .w_full()
                        .when_some(width, |el, width| el.w(px(width.max(0.))))
                        .gap_1()
                        .children((0..lines).map(|index| {
                            div()
                                .w(relative(if lines > 1 && index == lines - 1 {
                                    0.68
                                } else {
                                    1.
                                }))
                                .h(px(height.unwrap_or(12.).max(0.)))
                                .rounded(px(radius.unwrap_or(6.).max(0.)))
                                .bg(color)
                        }))
                };
                motion::pulse(path, skeleton, self.cx)
            }
            UiNode::Spinner {
                label, tone, size, ..
            } => {
                let settings = PluginSpinner {
                    color: tone_color(tone.as_deref(), self.cx),
                    size: match size.as_deref() {
                        Some("xs") => Size::XSmall,
                        Some("lg") => Size::Large,
                        Some("md") => Size::Medium,
                        _ => Size::Small,
                    },
                };
                h_flex()
                    .id(path)
                    .debug_selector(|| "plugin-node:spinner".into())
                    .items_center()
                    .gap_1p5()
                    .child(settings)
                    .children(label.as_ref().map(|text| {
                        Label::new(text.clone())
                            .text_xs()
                            .text_color(palette.text_secondary)
                    }))
                    .into_any_element()
            }
            UiNode::Kbd { keys, .. } => h_flex()
                .id(path)
                .debug_selector(|| "plugin-node:kbd".into())
                .self_start()
                .items_center()
                .px_1p5()
                .h(px(20.))
                .rounded(RADIUS_MICRO)
                .bg(palette.inset_bg)
                .border_1()
                .border_color(palette.control_border)
                .child(
                    Label::new(keys.clone())
                        .text_xs()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(palette.text_secondary),
                )
                .into_any_element(),
            UiNode::Link {
                label,
                action_id,
                payload,
                url,
                tone,
                ..
            } => {
                let color = tone_color(tone.as_deref(), self.cx).unwrap_or(palette.accent);
                let plugin = self.plugin.to_owned();
                let slot = self.slot;
                let action = action_id.clone();
                let payload = payload.clone().unwrap_or(Value::Null);
                let safe_url = url
                    .as_deref()
                    .and_then(|u| url::Url::parse(u).ok())
                    .filter(|u| matches!(u.scheme(), "http" | "https"))
                    .map(|u| u.to_string());
                h_flex()
                    .id(path)
                    .debug_selector(|| "plugin-node:link".into())
                    .self_start()
                    .cursor_pointer()
                    .child(
                        Label::new(label.clone())
                            .text_xs()
                            .font_medium()
                            .text_color(color),
                    )
                    .map(|el| self.slot.clickable(el))
                    .on_click(self.cx.listener(move |view, _, _, cx| {
                        if let Some(action) = &action {
                            view.plugin_action(
                                &plugin,
                                action,
                                payload.clone(),
                                slot.origin(),
                                |_| {},
                                cx,
                            );
                        } else if let Some(url) = &safe_url {
                            cx.open_url(url);
                        }
                    }))
                    .into_any_element()
            }
            _ => unreachable!(),
        }
    }

    #[inline(never)]
    fn render_data(&mut self, node: &UiNode, path: SharedString) -> AnyElement {
        let theme = self.cx.theme();
        match node {
            UiNode::Stat {
                label,
                value,
                unit,
                hint,
                ..
            } => {
                let value_color = self.primary_foreground.unwrap_or(theme.foreground);
                let label_color = self.primary_foreground.unwrap_or(theme.muted_foreground);
                let mut stat = v_flex()
                    .id(path.clone())
                    .debug_selector(|| "plugin-node:stat".into())
                    .w_full()
                    .min_w_0()
                    .gap(px(2.))
                    .map(|el| self.styled_node(el, node));
                let value_color = stat.text_style().color.unwrap_or(value_color);
                let label_color = stat.text_style().color.unwrap_or(label_color);
                stat.child(Label::new(label.clone()).text_xs().text_color(label_color))
                    .child(
                        h_flex()
                            .items_baseline()
                            .flex_wrap()
                            .gap_1()
                            .child(
                                Label::new(value.clone())
                                    .text_size(px(18.))
                                    .font_semibold()
                                    .font_features(tabular_numbers())
                                    .text_color(value_color),
                            )
                            .children(unit.as_ref().map(|unit| {
                                Label::new(unit.clone()).text_xs().text_color(label_color)
                            })),
                    )
                    .children(
                        hint.as_ref()
                            .map(|hint| Label::new(hint.clone()).text_xs().text_color(label_color)),
                    )
                    .into_any_element()
            }
            UiNode::Progress {
                value,
                label,
                value_label,
                tone,
                color,
                caption,
                tooltip,
                size,
                variant,
                ..
            } => {
                let palette = Palette::current(self.cx);
                let circle = *variant == Some(ProgressVariant::Circle);
                let small = size.as_deref() == Some("sm");
                let diameter = px(if small { 40. } else { 48. });
                let label_text = label.clone().unwrap_or_else(|| "进度".into());
                let color = color
                    .as_deref()
                    .map(progress_color)
                    .or_else(|| tone_color(tone.as_deref(), self.cx))
                    .unwrap_or(theme.primary);
                let mut card = v_flex()
                    .id(path.clone())
                    .debug_selector(|| "plugin-node:progress".into())
                    .w_full()
                    .min_w_0()
                    .gap_1p5();
                let value = *value;
                let indicator_label = label_text.clone();
                let indicator = move || {
                    if circle {
                        ProgressCircle::new("progress-circle")
                            .accessibility_label(indicator_label.clone())
                            .w(diameter)
                            .h(diameter)
                            .value(value.map_or(36., |v| (v * 100.) as f32))
                            .color(color)
                            .into_any_element()
                    } else if let Some(value) = value {
                        Progress::new("progress-bar")
                            .accessibility_label(indicator_label.clone())
                            .w_full()
                            .xsmall()
                            .value((value * 100.) as f32)
                            .color(color)
                            .into_any_element()
                    } else {
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded_full()
                            .bg(color.opacity(0.2))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(0.35))
                                    .mx_auto()
                                    .rounded_full()
                                    .bg(color),
                            )
                            .into_any_element()
                    }
                };
                let indicator = if value.is_none() {
                    base::Progress::new("pending-progress")
                        .indeterminate(true)
                        .accessibility_label(label_text)
                        .child(motion::pulse(
                            "progress",
                            move || div().child(indicator()),
                            self.cx,
                        ))
                        .into_any_element()
                } else {
                    indicator()
                };
                if circle {
                    card = card
                        .items_center()
                        .gap(px(2.))
                        .child(
                            div()
                                .relative()
                                .size(diameter)
                                .flex_shrink_0()
                                .debug_selector(|| {
                                    if small {
                                        "plugin-progress-ring:sm"
                                    } else {
                                        "plugin-progress-ring:md"
                                    }
                                    .into()
                                })
                                .child(indicator)
                                .when_some(value_label.clone(), |ring, text| {
                                    ring.child(
                                        h_flex().absolute().inset_0().justify_center().child(
                                            Label::new(text)
                                                .text_size(px(if small { 10. } else { 11. }))
                                                .font_medium()
                                                .font_features(tabular_numbers())
                                                .text_color(
                                                    self.frame
                                                        .foreground
                                                        .unwrap_or(palette.text_primary),
                                                ),
                                        ),
                                    )
                                }),
                        )
                        .when_some(label.clone(), |el, text| {
                            el.child(
                                Label::new(text)
                                    .when_some(self.frame.foreground, |el, c| el.text_color(c))
                                    .text_xs()
                                    .font_medium()
                                    .max_w_full()
                                    .truncate(),
                            )
                        });
                } else {
                    card = card
                        .child(
                            h_flex()
                                .justify_between()
                                .gap_2()
                                .children(label.as_ref().map(|label| {
                                    Label::new(label.clone())
                                        .when_some(self.frame.foreground, |el, c| el.text_color(c))
                                        .text_xs()
                                        .font_medium()
                                }))
                                .children(value_label.as_ref().map(|value| {
                                    Label::new(value.clone())
                                        .text_xs()
                                        .font_features(tabular_numbers())
                                        .text_color(
                                            self.frame.foreground.unwrap_or(theme.muted_foreground),
                                        )
                                })),
                        )
                        .child(indicator);
                }
                self.styled_node(card, node)
                    .when_some(caption.clone(), |el, text| {
                        el.child(
                            Label::new(text)
                                .text_size(px(11.))
                                .text_color(self.frame.foreground.unwrap_or(palette.text_secondary))
                                .max_w_full()
                                .truncate(),
                        )
                    })
                    .when_some(tooltip.clone(), |el, tip| {
                        el.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .into_any_element()
            }
            UiNode::KeyValue { items, .. } => v_flex()
                .id(path)
                .debug_selector(|| "plugin-node:key-value".into())
                .w_full()
                .min_w_0()
                .gap_1()
                .children(items.iter().enumerate().map(|(index, item)| {
                    h_flex()
                        .id(index)
                        .justify_between()
                        .gap_3()
                        .text_xs()
                        .child(
                            Label::new(item.key.clone())
                                .min_w_0()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            Label::new(item.value.clone())
                                .min_w_0()
                                .font_features(tabular_numbers())
                                .when(item.mono == Some(true), |text| {
                                    text.font_family(theme.mono_font_family.clone())
                                })
                                .when_some(
                                    tone_color(item.tone.as_deref(), self.cx),
                                    |text, color| text.text_color(color),
                                ),
                        )
                }))
                .into_any_element(),
            UiNode::Code {
                content, language, ..
            } => {
                let palette = Palette::current(self.cx);
                v_flex()
                    .id(path.clone())
                    .w_full()
                    .min_w_0()
                    .rounded(RADIUS_CONTROL)
                    .border_1()
                    .border_color(if palette.is_dark {
                        palette.control_border
                    } else {
                        palette.hairline
                    })
                    .bg(palette.md_code_bg)
                    .children(language.as_ref().map(|language| {
                        h_flex()
                            .h(px(26.))
                            .px(px(11.))
                            .items_center()
                            .border_b_1()
                            .border_color(palette.hairline)
                            .child(
                                Label::new(language.clone())
                                    .text_xs()
                                    .text_color(theme.muted_foreground),
                            )
                    }))
                    .child({
                        use std::hash::{DefaultHasher, Hash, Hasher};
                        let mut hasher = DefaultHasher::new();
                        path.hash(&mut hasher);
                        let block_key = hasher.finish();
                        let scroll_state = self
                            .window
                            .use_keyed_state(("plugin-code-scroll", block_key), self.cx, |_, _| {
                                super::markdown::CodeScrollState::default()
                            })
                            .read(self.cx)
                            .clone();
                        super::markdown::code_body(
                            language.as_deref().unwrap_or_default(),
                            &content.clone().into(),
                            palette,
                            &scroll_state,
                            block_key,
                            self.cx,
                        )
                    })
                    .into_any_element()
            }
            UiNode::EmptyState {
                title, description, ..
            } => v_flex()
                .id(path.clone())
                .w_full()
                .min_w_0()
                .gap_1()
                .py_2()
                .child(Label::new(title.clone()).text_sm().font_medium())
                .children(description.as_ref().map(|description| {
                    Label::new(description.clone())
                        .text_xs()
                        .text_color(theme.muted_foreground)
                }))
                .into_any_element(),
            UiNode::Markdown { content, .. } => TetherWindow::markdown(
                &format!("plugin/{}/{:?}/{path}", self.plugin, self.slot),
                content,
                self.markdown_workspace,
                &self.file_source,
                self.cx,
            )
            .id(path)
            .focusable()
            .into_any_element(),
            _ => unreachable!(),
        }
    }

    #[inline(never)]
    fn render_control(&mut self, node: &UiNode, path: SharedString) -> AnyElement {
        let compact = self.compact();
        let palette = Palette::current(self.cx);
        match node {
            UiNode::Button {
                label,
                action_id,
                payload,
                include_input_keys,
                disabled,
                tone,
                icon,
                icon_only,
                tooltip,
                pick_images_for_key,
                menu_items,
                diff,
                size,
                full_width,
                right_panel_trigger,
                popover_trigger,
                ..
            } => {
                let slot = self.slot;
                let payload = payload.clone().unwrap_or(Value::Null);
                let input_keys = include_input_keys.clone().unwrap_or_default();
                let plugin = self.plugin.to_owned();
                let action_id = action_id.clone();
                let pick_images_for_key = pick_images_for_key
                    .as_ref()
                    .map(|key| SharedString::from(format!("key/{key}")));
                let icon = icon.as_deref().and_then(surfaces::plugin_icon);
                let icon_only = *icon_only == Some(true) && icon.is_some();
                let disabled = disabled.unwrap_or(false);
                let mut button = Button::new(path.clone())
                    .min_w_0()
                    .max_w_full()
                    .disabled(disabled)
                    .accessibility_label(label.clone());
                let tip = tooltip.as_ref().unwrap_or(label).clone();
                if style::interactive(node) && !disabled {
                    // 组件托管提示和节点样式都需要独占 on_hover。原生提示不占用该监听器。
                    button
                        .interactivity()
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
                } else {
                    button = button.tooltip(tip);
                }
                button = match tone.as_deref() {
                    Some("primary") => button.primary(),
                    Some("secondary") => button.secondary(),
                    Some("danger") => button.danger(),
                    Some("success") => button.success(),
                    Some("warning") => button.warning(),
                    Some("info") => button.info(),
                    Some("ghost") => button.ghost(),
                    _ => button.outline(),
                };
                button = match size.as_deref() {
                    Some("xs") => button.xsmall(),
                    Some("md") => button,
                    _ if compact => button.xsmall(),
                    _ => button.small(),
                };
                button = if icon_only {
                    button
                        .size(px(match size.as_deref() {
                            Some("md") => 28.,
                            Some("sm") => 26.,
                            _ => 24.,
                        }))
                        .p_0()
                        .when(self.stretch_width, |el| el.self_start())
                        .flex_shrink_0()
                } else if *full_width == Some(true) {
                    button.w_full()
                } else {
                    button.when(self.stretch_width, |el| el.self_start())
                };
                button = self.styled_node(button, node);
                // Button 在实例样式之后应用自己的 hover / active 配色，同步当前帧。
                if !disabled && node.node_style().is_some() {
                    let bg = button
                        .style()
                        .background
                        .as_ref()
                        .and_then(|fill| fill.color()?.as_solid());
                    let fg = button.text_style().color;
                    let border = button.style().border_color;
                    if bg.is_some() || fg.is_some() || border.is_some() {
                        let (base, ink) = match tone.as_deref() {
                            Some("primary") => (palette.accent, palette.accent_foreground),
                            Some("secondary") => (palette.inset_bg, palette.text_primary),
                            Some("ghost") => (transparent_black(), palette.text_primary),
                            _ => tone_color(tone.as_deref(), self.cx)
                                .map_or((transparent_black(), palette.text_primary), |c| {
                                    (c.opacity(0.1), c)
                                }),
                        };
                        let color = bg.unwrap_or(base);
                        button = button
                            .custom(
                                gpui_kit::component::button::ButtonCustomVariant::new(self.cx)
                                    .foreground(fg.unwrap_or(ink))
                                    .color(border.unwrap_or(palette.control_border))
                                    .hover(color)
                                    .active(color),
                            )
                            .when(
                                bg.is_none()
                                    && node.node_style().is_some_and(|s| s.gradient.is_none()),
                                |button| button.bg(base),
                            );
                    }
                }
                if let Some(icon) = icon {
                    button = button.icon(Icon::new(icon).size(px(13.)));
                }
                let button = button.when(!icon_only, |button| {
                    if tone.as_deref() == Some("primary") {
                        button.label(label.clone())
                    } else {
                        button.child(
                            Label::new(label.clone())
                                .when_some(self.frame.foreground, |el, c| el.text_color(c))
                                .min_w_0()
                                .truncate(),
                        )
                    }
                });
                let mut button = if !menu_items.is_empty() && !disabled {
                    let key = SharedString::from(format!("plugin/{slot:?}/{plugin}/{path}"));
                    let menu_key = key.clone();
                    let view = self.cx.weak_entity();
                    let owner = view.clone();
                    let items = menu_items.clone();
                    button
                        .dropdown_menu(move |menu, _, cx| {
                            TetherWindow::clear_overlay_on_menu_release(
                                view.clone(),
                                menu_key.clone(),
                                cx,
                            );
                            items.iter().fold(
                                menu.min_w(px(144.)).max_w(px(320.)).scrollable(true),
                                |menu, item| {
                                    let label = item.label.clone();
                                    let color = tone_color(item.tone.as_deref(), cx)
                                        .filter(|_| !item.disabled);
                                    let plugin = plugin.clone();
                                    let view = view.clone();
                                    let action = item.action_id.clone();
                                    let payload = item.payload.clone().unwrap_or(Value::Null);
                                    menu.item(
                                        PopupMenuItem::element(move |_, _| {
                                            Label::new(label.clone())
                                                .truncate()
                                                .when_some(color, |el, c| el.text_color(c))
                                        })
                                        .accessibility_label(item.label.clone())
                                        .when_some(
                                            item.icon.as_deref().and_then(plugin_icon),
                                            |item, icon| item.icon(Icon::new(icon)),
                                        )
                                        .disabled(item.disabled)
                                        .on_click(
                                            move |_, _, cx| {
                                                let _ = view.update(cx, |view, cx| {
                                                    view.plugin_action(
                                                        &plugin,
                                                        &action,
                                                        payload.clone(),
                                                        slot.origin(),
                                                        |_| {},
                                                        cx,
                                                    )
                                                });
                                            },
                                        ),
                                    )
                                },
                            )
                        })
                        .on_open_change(move |open, _, cx| {
                            let _ = owner.update(cx, |view, cx| {
                                view.set_overlay_open(key.clone(), *open, cx)
                            });
                        })
                        .into_any_element()
                } else {
                    let diff = diff.as_ref().map(|target| {
                        (
                            target.diff_action,
                            SharedString::from(format!("key/{}", target.diff_key)),
                        )
                    });
                    button
                        .on_click(self.cx.listener(move |view, _, window, cx| {
                            if let Some((command, key)) = &diff {
                                cx.stop_propagation();
                                if let Some(diff) = view
                                    .plugins
                                    .cards
                                    .get(&plugin)
                                    .and_then(|card| card.shared_diffs.editors.get(key))
                                {
                                    diff.editor.update(cx, |editor, cx| {
                                        editor.command(*command, window, cx)
                                    });
                                }
                                return;
                            }
                            if let Some(path) = &pick_images_for_key {
                                cx.stop_propagation();
                                view.pick_plugin_images(&plugin, slot, path, window, cx);
                                return;
                            }
                            let Some(action_id) = &action_id else { return };
                            let mut textareas = Vec::new();
                            let mut payload = payload.clone();
                            if !input_keys.is_empty() {
                                let mut inputs = serde_json::Map::new();
                                if let Some((card, widgets)) =
                                    view.plugins.cards.get(&plugin).and_then(|card| {
                                        card.widgets.get(&slot).map(|widgets| (card, widgets))
                                    })
                                {
                                    for key in &input_keys {
                                        let path = SharedString::from(format!("key/{key}"));
                                        let value = match widgets.rendered_inputs.get(&path) {
                                            Some(PluginInputKind::Input) => {
                                                widgets.inputs[&path].state.read(cx).value()
                                            }
                                            Some(PluginInputKind::Textarea) => {
                                                let textarea = &widgets.textareas[&path];
                                                textareas.push(images::TextareaSubmission::new(
                                                    &plugin,
                                                    slot,
                                                    path,
                                                    textarea,
                                                    Some(key.clone()),
                                                ));
                                                textarea.state.read(cx).value()
                                            }
                                            None => {
                                                let Some(diff) =
                                                    card.shared_diffs.editors.get(&path)
                                                else {
                                                    continue;
                                                };
                                                diff.editor.read(cx).value(cx)
                                            }
                                        };
                                        inputs
                                            .insert(key.clone(), Value::String(value.to_string()));
                                    }
                                }
                                payload = match payload {
                                    Value::Object(mut object) => {
                                        object.insert("inputs".into(), Value::Object(inputs));
                                        Value::Object(object)
                                    }
                                    Value::Null => json!({"inputs": inputs}),
                                    value => json!({"value": value, "inputs": inputs}),
                                };
                            }
                            view.plugin_submit_with_images(
                                plugin.clone(),
                                action_id.clone(),
                                payload,
                                textareas,
                                slot,
                                window,
                                cx,
                            );
                        }))
                        .into_any_element()
                };
                if !disabled {
                    if *right_panel_trigger {
                        button = OverlayTrigger::wrap(button, self.right_panel_triggers);
                    }
                    if *popover_trigger {
                        button = OverlayTrigger::wrap(button, self.popover_triggers);
                    }
                }
                button
            }
            UiNode::Checkbox {
                label,
                checked,
                action_id,
                payload,
                disabled,
                ..
            } => {
                let declared = *checked;
                let local = self
                    .widgets
                    .checkboxes
                    .get(&path)
                    .filter(|(action, previous, _)| action == action_id && *previous == declared)
                    .map(|(_, _, value)| *value);
                if local.is_none() {
                    self.widgets.checkboxes.remove(&path);
                }
                let plugin = self.plugin.to_owned();
                let action = action_id.clone();
                let slot = self.slot;
                let extra = payload.clone();
                div()
                    .id(path.clone())
                    .debug_selector(|| "plugin-node:checkbox".into())
                    .child(
                        Checkbox::new("checkbox")
                            .small()
                            .label(label.clone())
                            .checked(local.unwrap_or(declared))
                            .disabled(disabled.unwrap_or(false))
                            .on_click(self.cx.listener(move |view, next: &bool, _, cx| {
                                let choice = (action.clone(), declared, *next);
                                let owner = plugin.clone();
                                let path = path.clone();
                                let body = match &extra {
                                    Some(Value::Object(map)) => {
                                        let mut merged = map.clone();
                                        merged.insert("checked".into(), json!(next));
                                        Value::Object(merged)
                                    }
                                    _ => json!({ "checked": next }),
                                };
                                view.plugin_action(
                                    &plugin,
                                    &action,
                                    body,
                                    slot.origin(),
                                    move |view| {
                                        if let Some(widgets) =
                                            view.plugins.widgets_mut(&owner, slot)
                                        {
                                            widgets.checkboxes.insert(path, choice);
                                        }
                                    },
                                    cx,
                                );
                            })),
                    )
                    .into_any_element()
            }
            UiNode::Input {
                placeholder,
                action_id,
                value,
                label,
                grow,
                width,
                ..
            } => {
                let placeholder = placeholder.as_deref().unwrap_or_default();
                let slot = self.slot;
                if self
                    .widgets
                    .inputs
                    .get(&path)
                    .is_some_and(|input| input.action_id != *action_id)
                {
                    self.widgets.inputs.remove(&path);
                }
                let input = self.widgets.inputs.entry(path).or_insert_with(|| {
                    let state = self.cx.new(|cx| {
                        InputState::new(self.window, cx)
                            .placeholder(placeholder.to_owned())
                            .default_value(value.clone())
                    });
                    let plugin = self.plugin.to_owned();
                    let action = action_id.clone();
                    let subscription = self.cx.subscribe_in(
                        &state,
                        self.window,
                        move |view, input, event, _, cx| {
                            if matches!(
                                event,
                                InputEvent::PressEnter {
                                    secondary: false,
                                    shift: false
                                }
                            ) {
                                let value = input.read(cx).value();
                                view.plugin_action(
                                    &plugin,
                                    &action,
                                    json!({ "value": value.as_str() }),
                                    slot.origin(),
                                    |_| {},
                                    cx,
                                );
                            }
                        },
                    );
                    PluginInput {
                        action_id: action_id.clone(),
                        declared: value.clone(),
                        placeholder: placeholder.into(),
                        state,
                        _subscription: subscription,
                    }
                });
                if input.declared != *value {
                    if input.state.read(self.cx).value().as_str() != value {
                        input.state.update(self.cx, |input, cx| {
                            input.set_value(value.clone(), self.window, cx)
                        });
                    }
                    input.declared.clone_from(value);
                }
                if input.placeholder != placeholder {
                    input.state.update(self.cx, |input, cx| {
                        input.set_placeholder(placeholder.to_owned(), self.window, cx)
                    });
                    input.placeholder = placeholder.into();
                }
                let field = Input::new(&input.state)
                    .small()
                    .min_w_0()
                    .w_full()
                    .aria_label(SharedString::from(
                        label
                            .as_deref()
                            .filter(|label| !label.is_empty())
                            .or_else(|| (!placeholder.is_empty()).then_some(placeholder))
                            .unwrap_or("插件输入")
                            .to_owned(),
                    ));
                if let Some(w) = *width {
                    div()
                        .w(px(w))
                        .min_w_0()
                        .flex_shrink_0()
                        .child(field)
                        .into_any_element()
                } else if *grow == Some(true) {
                    div().flex_1().min_w_0().child(field).into_any_element()
                } else {
                    field.into_any_element()
                }
            }
            UiNode::Switch {
                label,
                checked,
                action_id,
                ..
            } => {
                let declared = *checked;
                let local = self
                    .widgets
                    .switches
                    .get(&path)
                    .filter(|(action, previous, _)| action == action_id && *previous == declared)
                    .map(|(_, _, value)| *value);
                if local.is_none() {
                    self.widgets.switches.remove(&path);
                }
                let plugin = self.plugin.to_owned();
                let action = action_id.clone();
                let slot = self.slot;
                div()
                    .id(path.clone())
                    .debug_selector(|| "plugin-node:switch".into())
                    .child(
                        Switch::new("switch")
                            .small()
                            .label(label.clone())
                            .checked(local.unwrap_or(declared))
                            .on_change(self.cx.listener(move |view, next: &bool, _, cx| {
                                let choice = (action.clone(), declared, *next);
                                let owner = plugin.clone();
                                let path = path.clone();
                                view.plugin_action(
                                    &plugin,
                                    &action,
                                    json!({ "checked": next }),
                                    slot.origin(),
                                    move |view| {
                                        if let Some(widgets) =
                                            view.plugins.widgets_mut(&owner, slot)
                                        {
                                            widgets.switches.insert(path, choice);
                                        }
                                    },
                                    cx,
                                );
                            })),
                    )
                    .into_any_element()
            }
            UiNode::Segmented {
                options,
                selected,
                action_id,
                full_width,
                ..
            } => {
                let (selected, choose) =
                    self.selection(&path, options, selected.as_deref(), action_id);
                let selected_index = options
                    .iter()
                    .position(|option| Some(&option.value) == selected.as_ref());
                let choose = Rc::new(choose);
                let active_border = palette.segment_border();
                let full_width = *full_width == Some(true);
                let slider = motion::SegmentSlider::new(
                    (ElementId::from("plugin-segments"), path.clone()),
                    selected_index.is_some(),
                    self.window,
                    self.cx,
                );
                palette
                    .segmented_track(slider.track(base::Tabs::new(path), palette))
                    .debug_selector(|| "plugin-node:segmented".into())
                    .flex()
                    .flex_row_dir(self.cx)
                    .gap(px(2.))
                    .min_w_0()
                    .max_w_full()
                    .when(full_width, |el| el.w_full())
                    .when(!full_width, |el| el.flex_shrink_0().overflow_x_scroll())
                    .children(options.iter().enumerate().map(|(index, option)| {
                        let choose = choose.clone();
                        let value = option.value.clone();
                        let active = selected_index == Some(index);
                        let tab = base::Tab::new(("segment", index))
                            .debug_selector(move || format!("plugin-segment:{index}"))
                            .selected(active)
                            .accessibility_label(option.label.clone())
                            .set_position(index + 1, options.len())
                            .h_6()
                            .px_2()
                            .min_w_0()
                            .when(full_width, |tab| tab.flex_1())
                            .when(!full_width, |tab| tab.flex_shrink_0())
                            .rounded(RADIUS_CONTROL)
                            .border_1()
                            .border_color(transparent_black())
                            .focus_visible(|style| style.border_color(palette.accent))
                            .text_sm()
                            .text_color(palette.text_secondary)
                            .styles(|styles| {
                                styles.selected(|style| {
                                    style.text_color(palette.text_primary).when(
                                        !slider.paints_selection(),
                                        |style| {
                                            style.bg(palette.surface_bg).border_color(active_border)
                                        },
                                    )
                                })
                            })
                            .when(!active, |tab| {
                                tab.hover(|style| {
                                    style.bg(palette.hover()).text_color(palette.text_primary)
                                })
                            })
                            .child(div().min_w_0().truncate().child(option.label.clone()))
                            .on_click(move |_, _, cx| choose(&value, cx));
                        slider.segment(tab, active)
                    }))
                    .into_any_element()
            }
            _ => unreachable!(),
        }
    }

    fn model_picker(&mut self, node: &UiNode, path: SharedString) -> AnyElement {
        let UiNode::ModelPicker {
            action_id,
            runner_id,
            model,
            thinking_level,
            service_tier,
            allow_runner_switch,
            allow_default,
            disabled,
            full_width,
            placeholder,
            payload,
            ..
        } = node
        else {
            unreachable!()
        };
        let declared = DraftOptions {
            runner_id: runner_id.clone(),
            model: model.clone(),
            thinking_level: thinking_level.clone(),
            service_tier: service_tier.clone(),
        };
        let widget = self
            .widgets
            .model_pickers
            .entry(path.clone())
            .or_insert_with(|| PluginModelPicker {
                action: action_id.clone(),
                declared: declared.clone(),
                optimistic: None,
                state: PickerState::default(),
            });
        if widget.action != *action_id {
            widget.action.clone_from(action_id);
            widget.state = PickerState::default();
            widget.optimistic = None;
        }
        // 插件可以重绘其他内容，同时继续声明相同的旧值。
        if widget.declared != declared {
            widget.declared = declared;
            widget.optimistic = None;
        }
        let selection = widget
            .optimistic
            .as_ref()
            .unwrap_or(&widget.declared)
            .clone();
        let plugin = self.plugin.to_owned();
        let action = action_id.clone();
        let surface = self.slot;
        let payload = payload.as_ref().and_then(Value::as_object).cloned();
        ModelPicker {
            key: format!("plugin/{surface:?}/{plugin}/{path}/model-picker").into(),
            selection,
            state: widget.state.clone(),
            console: self.console,
            allow_runner_switch: allow_runner_switch.unwrap_or(true),
            allow_default: allow_default.unwrap_or(false),
            disabled: disabled.unwrap_or(false),
            full_width: full_width.unwrap_or(false),
            placeholder: placeholder.as_deref().unwrap_or("选择模型"),
            composer: None,
            right_panel_triggers: (surface == Surface::Slot(PluginSlot::RightPanel))
                .then_some(self.right_panel_triggers),
            popover_triggers: (surface == Surface::Slot(PluginSlot::Popover))
                .then_some(self.popover_triggers),
        }
        .render(
            move |view, selection, cx| {
                let Some(widget) = view
                    .plugins
                    .widgets_mut(&plugin, surface)
                    .and_then(|widgets| widgets.model_pickers.get_mut(&path))
                    .filter(|widget| widget.action == action)
                else {
                    return;
                };
                if widget.optimistic.as_ref().unwrap_or(&widget.declared) == &selection {
                    return;
                }
                widget.optimistic = Some(selection.clone());
                let mut payload = payload.clone().unwrap_or_default();
                payload.insert("runner_id".into(), json!(selection.runner_id));
                payload.insert("model".into(), json!(selection.model));
                payload.insert("thinking_level".into(), json!(selection.thinking_level));
                payload.insert("service_tier".into(), json!(selection.service_tier));
                view.plugin_action(
                    &plugin,
                    &action,
                    Value::Object(payload),
                    surface.origin(),
                    |_| {},
                    cx,
                );
            },
            self.window,
            self.cx,
        )
    }

    fn tabs(&mut self, path: SharedString, tabs: &[TabItem], declared: Option<&str>) -> AnyElement {
        let chosen = self.widgets.tabs.get(&path).map(String::as_str);
        let Some(active) = active_tab_index(tabs, declared, chosen) else {
            return div().into_any_element();
        };
        let plugin = self.plugin.to_owned();
        let slot = self.slot;
        let ids: Vec<_> = tabs.iter().map(|tab| tab.id.clone()).collect();
        let control = path.clone();
        let bar = TabBar::new("tab-bar")
            .underline()
            .small()
            .w_full()
            .min_w_0()
            .max_width(px(132.))
            .children(tabs.iter().map(|tab| Tab::from(tab.label.clone())))
            .selected_index(active)
            .on_click(self.cx.listener(move |view, index: &usize, _, cx| {
                if let Some(widgets) = view.plugins.widgets_mut(&plugin, slot) {
                    widgets.tabs.insert(control.clone(), ids[*index].clone());
                    cx.notify();
                }
            }));
        let tab = &tabs[active];
        let tab_path = format!("{path}/tab:{}:{}", tab.id.len(), tab.id);
        let content =
            v_flex()
                .w_full()
                .gap_2()
                .children(
                    tab.children
                        .iter()
                        .enumerate()
                        .filter_map(|(index, child)| {
                            self.node(child, format!("{tab_path}/{index}").into(), false)
                        }),
                );
        v_flex()
            .id(path)
            .min_w_0()
            .w_full()
            .gap_2()
            .child(bar)
            .child(motion::enter(
                content,
                SharedString::from(tab_path),
                motion::HOVER,
                point(px(0.), px(0.)),
                false,
                self.cx,
            ))
            .into_any_element()
    }

    fn select(
        &mut self,
        path: SharedString,
        action_id: &str,
        options: &[SelectOption],
        declared: Option<&str>,
        placeholder: Option<&str>,
    ) -> AnyElement {
        let (selected, choose) = self.selection(&path, options, declared, action_id);
        let title: SharedString = options
            .iter()
            .find(|option| Some(&option.value) == selected.as_ref())
            .map_or_else(
                || placeholder.unwrap_or("请选择").to_owned(),
                |option| option.label.clone(),
            )
            .into();
        let menu = format!("plugin/{:?}/{}/{path}", self.slot, self.plugin);
        plugin_dropdown(
            Button::new(path)
                .outline()
                .small()
                .w_full()
                .min_w_0()
                .max_w_full()
                .when(self.slot == Surface::Slot(PluginSlot::Popover), |button| {
                    button.xsmall()
                })
                .disabled(options.is_empty())
                .accessibility_label(title.clone())
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .justify_between()
                        .gap_1()
                        .child(Label::new(title).min_w_0().truncate())
                        .child(
                            Icon::new(AppIcon::ChevronDown)
                                .size(px(14.))
                                .flex_shrink_0(),
                        ),
                ),
            options.to_vec(),
            selected,
            menu.into(),
            self.cx.weak_entity(),
            choose,
        )
        .into_any_element()
    }

    fn selection(
        &mut self,
        path: &SharedString,
        options: &[SelectOption],
        declared: Option<&str>,
        action_id: &str,
    ) -> (Option<String>, impl Fn(&str, &mut App) + use<>) {
        let (selected, keep_choice) =
            selected_option(options, action_id, declared, self.widgets.selects.get(path));
        if !keep_choice {
            self.widgets.selects.remove(path);
        }
        let selected = selected.map(|option| option.value.clone());
        let current = selected.clone();
        let plugin = self.plugin.to_owned();
        let action = action_id.to_owned();
        let slot = self.slot;
        let declared = declared.map(str::to_owned);
        let path = path.clone();
        let view = self.cx.weak_entity();
        (selected, move |value: &str, cx: &mut App| {
            if let Some(payload) = selection_payload(current.as_deref(), value) {
                let _ = view.update(cx, |view, cx| {
                    let selected_plugin = plugin.clone();
                    let path = path.clone();
                    let selected = SelectChoice {
                        action_id: action.clone(),
                        declared: declared.clone(),
                        value: value.to_owned(),
                    };
                    view.plugin_action(
                        &plugin,
                        &action,
                        payload,
                        slot.origin(),
                        move |view| {
                            if let Some(widgets) = view.plugins.widgets_mut(&selected_plugin, slot)
                            {
                                widgets.selects.insert(path, selected);
                            }
                        },
                        cx,
                    );
                });
            }
        })
    }
}

// 过渡中的旧树只能生成静态图元。没有 Window、Context、控件缓存或动作分派入口。
fn surface_preview(root: &UiNode, cx: &App) -> AnyElement {
    fn paint(node: &UiNode, cx: &App) -> Option<AnyElement> {
        let palette = Palette::current(cx);
        let column = v_flex().min_w_0().gap_1();
        let children = |nodes: &[UiNode]| {
            nodes
                .iter()
                .filter_map(|child| paint(child, cx))
                .collect::<Vec<_>>()
        };
        let element = match node {
            UiNode::Box {
                visible: Some(false),
                ..
            }
            | UiNode::Card {
                visible: Some(false),
                ..
            }
            | UiNode::Section {
                visible: Some(false),
                ..
            }
            | UiNode::Alert {
                visible: Some(false),
                ..
            } => return None,
            UiNode::Box {
                children: nodes,
                direction,
                gap,
                padding,
                padding_x,
                padding_y,
                width,
                height,
                surface,
                ..
            } => {
                let pad = spacing_px(padding.as_deref(), 0.);
                column
                    .when(direction.as_deref() == Some("row"), |el| {
                        el.flex_row().items_center()
                    })
                    .gap(spacing_px(gap.as_deref(), 4.))
                    .px(spacing_px(padding_x.as_deref(), pad.into()))
                    .py(spacing_px(padding_y.as_deref(), pad.into()))
                    .when_some(*width, |el, w| el.w(px(w)))
                    .when_some(*height, |el, h| el.h(px(h)))
                    .when(surface.is_some(), |el| {
                        el.bg(palette.surface_bg).rounded_md()
                    })
                    .children(children(nodes))
            }
            UiNode::Row {
                children: nodes,
                gap,
                ..
            } => h_flex()
                .gap(spacing_px(gap.as_deref(), 4.))
                .children(children(nodes)),
            UiNode::Column {
                children: nodes, ..
            }
            | UiNode::Grid {
                children: nodes, ..
            }
            | UiNode::Scroll {
                children: nodes, ..
            } => column.children(children(nodes)),
            UiNode::Section {
                children: nodes,
                title,
                ..
            } => column.p_2().child(title.clone()).children(children(nodes)),
            UiNode::Card {
                children: nodes,
                title,
                ..
            } => column
                .p_2()
                .children(title.clone())
                .children(children(nodes)),
            UiNode::Text {
                value, tone, style, ..
            } => div()
                .truncate()
                .text_sm()
                .when(style.as_deref() == Some("caption"), |el| el.text_xs())
                .when_some(tone_color(tone.as_deref(), cx), |el, color| {
                    el.text_color(color)
                })
                .child(value.clone()),
            UiNode::Badge { label, .. } | UiNode::Button { label, .. } => {
                div().px_1().text_xs().truncate().child(label.clone())
            }
            UiNode::Icon { name, .. } => {
                div().children(plugin_icon(name).map(|icon| Icon::new(icon).size(px(16.))))
            }
            UiNode::Spacer { .. } => div().flex_1(),
            UiNode::Divider { .. } => div().h(px(1.)).bg(palette.hairline),
            UiNode::Markdown { content, .. } | UiNode::Code { content, .. } => {
                div().text_sm().child(content.clone())
            }
            _ => div().h(px(18.)).rounded_md().bg(palette.hairline),
        };
        Some(element.into_any_element())
    }
    v_flex()
        .debug_selector(|| "surface-preview".into())
        .relative()
        .min_h_0()
        .overflow_hidden()
        .children(paint(root, cx))
        .child(div().absolute().inset_0().occlude())
        .into_any_element()
}

struct PluginSurfaceTree {
    clip: bool,
    id: ElementId,
    child: AnyElement,
}

impl Element for PluginSurfaceTree {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(self.clip.then_some(ContentMask { bounds }), |window| {
            self.child.prepaint(window, cx)
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(self.clip.then_some(ContentMask { bounds }), |window| {
            self.child.paint(window, cx)
        });
    }
}

fn reveals_on_hover(child: &UiNode) -> bool {
    matches!(
        child,
        UiNode::Box {
            reveal_on_hover: true,
            ..
        } | UiNode::Row {
            reveal_on_hover: true,
            ..
        }
    )
}

fn plugin_dropdown(
    button: Button,
    options: Vec<SelectOption>,
    selected: Option<String>,
    overlay_key: SharedString,
    view: WeakEntity<TetherWindow>,
    choose: impl Fn(&str, &mut App) + 'static,
) -> impl IntoElement {
    let choose = Rc::new(choose);
    let overlay_view = view.clone();
    let menu_key = overlay_key.clone();
    button
        .dropdown_menu(move |menu, _, cx| {
            TetherWindow::clear_overlay_on_menu_release(view.clone(), menu_key.clone(), cx);
            options.iter().fold(
                menu.min_w(px(144.)).max_w(px(320.)).scrollable(true),
                |menu, option| {
                    let current = selected.as_ref() == Some(&option.value);
                    let value = option.value.clone();
                    let choose = choose.clone();
                    menu.item(
                        PopupMenuItem::new(option.label.clone())
                            .when(current, |item| item.icon(Icon::new(AppIcon::Check)))
                            .on_click(move |_, _, cx| {
                                if !current {
                                    choose(&value, cx);
                                }
                            }),
                    )
                },
            )
        })
        .on_open_change(move |open, _, cx| {
            let _ = overlay_view.update(cx, |view, cx| {
                view.set_overlay_open(overlay_key.clone(), *open, cx);
            });
        })
}

fn spacing_px(size: Option<&str>, default: f32) -> Pixels {
    px(match size {
        Some("none") => 0.,
        Some("xs") => 4.,
        Some("sm") => 8.,
        Some("md") => 12.,
        Some("lg") => 16.,
        Some("xl") => 20.,
        _ => default,
    })
}

fn radius_px(radius: Option<&str>, default: Pixels) -> Pixels {
    match radius {
        Some("none") => px(0.),
        Some("sm") => RADIUS_MICRO,
        Some("md") => RADIUS_CONTROL,
        Some("lg") => RADIUS_CARD,
        Some("full") => px(999.),
        _ => default,
    }
}

fn surface_color(surface: Option<&str>, palette: Palette) -> Option<Hsla> {
    match surface {
        Some("canvas") => Some(palette.canvas_bg),
        Some("lane") => Some(palette.soft_bg),
        Some("surface") => Some(palette.surface_bg),
        Some("inset") => Some(palette.inset_bg),
        Some("accent") => Some(palette.accent.opacity(0.14)),
        Some("info") => Some(palette.tool_verb.opacity(0.14)),
        Some("success") => Some(palette.status_ok.opacity(0.14)),
        Some("warning") => Some(palette.status_warning.opacity(0.14)),
        Some("danger") => Some(palette.status_error.opacity(0.14)),
        Some("bot" | "brain") => Some(palette.bot_accent.opacity(0.15)),
        _ => None,
    }
}

fn apply_flex_alignment(
    mut el: Stateful<Div>,
    align: Option<&str>,
    justify: Option<&str>,
) -> Stateful<Div> {
    el = match align {
        Some("start") => el.items_start(),
        Some("center") => el.items_center(),
        Some("end") => el.items_end(),
        Some("stretch") => el.items_stretch(),
        _ => el,
    };
    match justify {
        Some("start") => el.justify_start(),
        Some("center") => el.justify_center(),
        Some("end") => el.justify_end(),
        Some("between") => el.justify_between(),
        _ => el,
    }
}

fn progress_color(color: &str) -> Hsla {
    rgb(u32::from_str_radix(&color[1..], 16).expect("协议已校验 #RRGGBB")).into()
}

pub(in crate::ui) fn tone_color(tone: Option<&str>, cx: &App) -> Option<Hsla> {
    let palette = Palette::current(cx);
    match tone {
        Some("neutral") => Some(palette.text_primary),
        Some("accent") => Some(palette.accent),
        Some("info") => Some(palette.tool_verb),
        Some("muted") => Some(palette.text_secondary),
        Some("on_primary") => Some(palette.accent_foreground),
        Some("success") => Some(palette.status_ok),
        Some("warning") => Some(palette.status_warning),
        Some("danger") => Some(palette.status_error),
        Some("bot" | "brain") => Some(palette.bot_accent),
        _ => None,
    }
}

fn active_tab_index(
    tabs: &[TabItem],
    declared: Option<&str>,
    chosen: Option<&str>,
) -> Option<usize> {
    let index = |id: &str| tabs.iter().position(|tab| tab.id == id);
    chosen
        .and_then(index)
        .or_else(|| declared.and_then(index))
        .or_else(|| (!tabs.is_empty()).then_some(0))
}

fn selected_option<'a>(
    options: &'a [SelectOption],
    action_id: &str,
    declared: Option<&str>,
    chosen: Option<&SelectChoice>,
) -> (Option<&'a SelectOption>, bool) {
    let option = |value: &str| options.iter().find(|option| option.value == value);
    let local = chosen
        .filter(|choice| choice.action_id == action_id && choice.declared.as_deref() == declared)
        .and_then(|choice| option(&choice.value));
    (local.or_else(|| declared.and_then(option)), local.is_some())
}

fn selection_payload(current: Option<&str>, value: &str) -> Option<Value> {
    (current != Some(value)).then(|| json!({ "value": value }))
}

fn render_table(
    path: SharedString,
    columns: &[String],
    rows: &[Vec<String>],
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let count = columns
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or_default());
    let line = |id: ElementId, values: &[String], header: bool| {
        h_flex()
            .id(id)
            .w_full()
            .border_color(theme.border)
            .when(header, |row| row.bg(theme.muted).font_semibold())
            .when(!header, |row| row.border_t_1())
            .children((0..count).map(|index| {
                let text = SharedString::from(values.get(index).cloned().unwrap_or_default());
                div()
                    .id(index)
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .py_1p5()
                    .when(index > 0, |cell| {
                        cell.border_l_1().border_color(theme.border)
                    })
                    .when(!text.is_empty(), |cell| {
                        cell.tooltip({
                            let text = text.clone();
                            move |window, cx| {
                                Tooltip::new(text.clone()).max_w(px(360.)).build(window, cx)
                            }
                        })
                    })
                    .child(Label::new(text).font_features(tabular_numbers()).truncate())
            }))
    };
    v_flex()
        .id(path)
        .w_full()
        .min_w_0()
        .text_xs()
        .rounded(RADIUS_CONTROL)
        .border_1()
        .border_color(theme.border)
        .overflow_x_scroll()
        .child(
            v_flex()
                .w_full()
                .min_w(px(count as f32 * 80.))
                .when(count > 0, |table| {
                    table.child(line("head".into(), columns, true))
                })
                .children(
                    rows.iter()
                        .enumerate()
                        .map(|(index, row)| line(index.into(), row, false)),
                )
                .when(rows.is_empty(), |table| {
                    table.child(
                        Label::new("暂无数据")
                            .px_2()
                            .py_1p5()
                            .text_color(theme.muted_foreground),
                    )
                }),
        )
}

fn render_logs(
    id: impl Into<ElementId>,
    entries: impl Iterator<Item = SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let mut entries = entries.peekable();
    let empty = entries.peek().is_none();
    v_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .max_h(px(156.))
        .gap_1()
        .p_2()
        .rounded(RADIUS_CONTROL)
        .bg(theme.muted)
        .overflow_y_scroll()
        .text_xs()
        .when(empty, |logs| {
            logs.child(Label::new("暂无日志").text_color(theme.muted_foreground))
        })
        .children(entries.enumerate().map(|(index, line)| {
            Label::new(line)
                .id(index)
                .min_w_0()
                .font_family(theme.mono_font_family.clone())
        }))
}

#[cfg(test)]
mod header_tests {
    use super::{
        json, FileSource, Palette, PluginRenderer, PluginSlot, PluginWidgets, Surface,
        TetherWindow, View,
    };
    use gpui_kit::{
        px, size, AppContext, Context, Entity, IntoElement, MouseButton, MouseDownEvent,
        PlatformInput, Render, TestAppContext, VisualTestContext, Window,
    };

    #[gpui_kit::test]
    fn clickable_box_claims_mouse_down_only_in_the_header(cx: &mut TestAppContext) {
        struct Fixture(Entity<TetherWindow>, PluginSlot);
        impl Render for Fixture {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |view, cx| {
                    let node = serde_json::from_value(json!({
                        "kind":"box", "width":96, "height":28, "action_id":"toggle",
                        "children":[{"kind":"text","value":"成员"}]
                    }))
                    .unwrap();
                    PluginRenderer {
                        plugin: "fixture",
                        slot: Surface::Slot(self.1),
                        fixed_main: false,
                        markdown_workspace: None,
                        file_source: FileSource::Focus,
                        thumbnails: &view.thumbnails,
                        console: &view.state,
                        right_panel_triggers: &view.plugins.right_panel_triggers,
                        popover_triggers: &view.plugins.popover_triggers,
                        header_tabs: None,
                        context_actions: &mut None,
                        shared_diffs: None,
                        widgets: &mut PluginWidgets::default(),
                        window,
                        surface_background: Palette::current(cx).canvas_bg,
                        cx,
                        primary_foreground: None,
                        frame: Default::default(),
                        stretch_width: true,
                    }
                    .root(&node)
                })
            }
        }
        cx.update(gpui_kit::init);
        for slot in [PluginSlot::MainHeader, PluginSlot::MainView] {
            let handle = cx.open_window(size(px(400.), px(160.)), |window, cx| {
                Fixture(
                    cx.new(|cx| TetherWindow::loading(window, cx, View::Command, false)),
                    slot,
                )
            });
            let mut visual = VisualTestContext::from_window(handle.into(), cx);
            visual.update(|window, cx| window.draw(cx).clear(cx));
            let position = visual.debug_bounds("plugin-node:box").unwrap().center();
            let event = MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            };
            let result = visual
                .update(|window, cx| window.dispatch_event(PlatformInput::MouseDown(event), cx));
            assert_eq!(result.default_prevented, slot == PluginSlot::MainHeader);
        }
    }
}
