mod approval;
pub(super) mod minimap;
pub(super) mod question;

#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui_kit::{
    assets::IconNamed,
    base::{
        animation::cubic_bezier,
        h_flex,
        input::Paste,
        motion::{transition, MotionReveal, Transition},
        v_flex, ElementExt, SelectableText, StyledExt,
    },
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::{
            Enter, Escape, IndentInline, InputEvent, MoveDown, MoveUp, Textarea, TextareaState,
        },
        label::Label,
        menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
        popover::Popover,
        tooltip::Tooltip,
        ActiveTheme, Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{
    is_local_prompt_sender, FollowUpMode, FollowUpOutcome, ImageAttachment, QueuedPrompt,
    RunnerInfo, Session, SessionEvent, SessionEventKind, SessionOrigin, SessionStatus,
};

use crate::{
    attachments::{self, AttachmentSource, ThumbnailKey, ThumbnailSize, MAX_IMAGES},
    icons::AppIcon,
    state::origin_label,
    terminal,
};

use self::minimap::SessionViewport;

use super::{
    icon_button,
    motion::{quiet_button, running_dot, HOVER},
    new_session::missing_composer_requirement,
    palette::Palette,
    reading_position::ReadingAnchor,
    slash_composer::SlashAction,
    status_dot,
    toast::ToastKind,
    RightPanelMode, TetherWindow, View, CHROME_TOP, PLUGIN_PANEL_WIDTH, RAIL_WIDTH, READING_WIDTH,
    SIDEBAR_WIDTH,
};

const WORKSPACE_SESSION_PAGE: usize = 5;
const SESSION_TURN_PAGE: usize = 5;
const PROMPT_PREVIEW_LINES: usize = 4;
const PROMPT_PREVIEW_CHARS: usize = 240;
const TITLE_MARQUEE_INITIAL_PAUSE: f32 = 0.35;
const TITLE_MARQUEE_END_PAUSE: f32 = 0.9;
const TITLE_MARQUEE_SPEED: f32 = 36.;
const SESSION_LOCATE_FLASH: Duration = Duration::from_millis(720);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SessionSortMode {
    #[default]
    RecentUpdated,
    RecentCreated,
    Title,
    Manual,
}

impl SessionSortMode {
    const ALL: [Self; 4] = [
        Self::RecentUpdated,
        Self::RecentCreated,
        Self::Title,
        Self::Manual,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::RecentUpdated => "最近完成",
            Self::RecentCreated => "最近创建",
            Self::Title => "按名称",
            Self::Manual => "手动排序",
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn serialize(self) -> &'static str {
        match self {
            Self::RecentUpdated => "recent_updated",
            Self::RecentCreated => "recent_created",
            Self::Title => "title",
            Self::Manual => "manual",
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn parse(value: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|mode| mode.serialize() == value)
            .unwrap_or_default()
    }
}

pub(super) type WorkspaceSessionOrder = HashMap<String, Vec<String>>;

#[cfg(any(target_os = "macos", test))]
pub(super) fn serialize_workspace_session_order(order: &WorkspaceSessionOrder) -> String {
    serde_json::to_string(order).expect("工作区会话顺序可以序列化为 JSON")
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_workspace_session_order(value: &str) -> WorkspaceSessionOrder {
    serde_json::from_str(value).unwrap_or_default()
}

fn format_copyable_session_id(runner_id: &str, external_id: &str) -> String {
    if runner_id.is_empty() {
        external_id.to_string()
    } else {
        format!("{runner_id}:{external_id}")
    }
}

fn sort_workspace_sessions(
    sessions: &mut [&Session],
    mode: SessionSortMode,
    manual_order: &[String],
) {
    use std::cmp::Reverse;

    let latest_attention = sessions
        .iter()
        .filter_map(|session| session.last_attention_at_ms)
        .max();
    let needs_attention = |session: &Session| {
        session.last_attention_at_ms.is_some() && session.last_attention_at_ms == latest_attention
    };
    match mode {
        SessionSortMode::RecentUpdated => {
            sessions.sort_by_key(|&session| {
                (
                    Reverse(session.last_attention_at_ms),
                    Reverse(session.updated_at_ms),
                    session.id.as_str(),
                )
            });
        }
        SessionSortMode::RecentCreated => {
            sessions.sort_by_key(|&session| {
                (
                    Reverse(needs_attention(session)),
                    Reverse(session.created_at_ms),
                    session.id.as_str(),
                )
            });
        }
        SessionSortMode::Title => {
            sessions.sort_by_cached_key(|&session| {
                (
                    Reverse(needs_attention(session)),
                    session.title.to_lowercase(),
                    session.id.as_str(),
                )
            });
        }
        SessionSortMode::Manual => {
            let ranks: HashMap<_, _> = manual_order
                .iter()
                .map(String::as_str)
                .enumerate()
                .map(|(rank, id)| (id, rank + 1))
                .collect();
            sessions.sort_by_key(|&session| {
                (
                    ranks.get(session.id.as_str()).copied().unwrap_or(0),
                    Reverse(session.updated_at_ms),
                    session.id.as_str(),
                )
            });
        }
    }
}

fn grouped_workspace_sessions<'a>(
    sessions: impl Iterator<Item = &'a Session>,
    mode: SessionSortMode,
    order: &WorkspaceSessionOrder,
) -> HashMap<&'a str, Vec<&'a Session>> {
    let mut groups = HashMap::<_, Vec<_>>::new();
    for session in sessions {
        groups
            .entry(session.workspace_id.as_str())
            .or_default()
            .push(session);
    }
    for (id, sessions) in &mut groups {
        sort_workspace_sessions(sessions, mode, order.get(*id).map_or(&[], Vec::as_slice));
    }
    groups
}

fn title_overflow(text_width: Pixels, container_width: Pixels) -> Option<f32> {
    let overflow = f32::from(text_width - container_width).max(0.);
    (container_width > Pixels::ZERO && overflow > 2.).then_some(overflow)
}

fn title_marquee_duration(overflow: f32) -> f32 {
    TITLE_MARQUEE_INITIAL_PAUSE + overflow / TITLE_MARQUEE_SPEED + TITLE_MARQUEE_END_PAUSE
}

fn title_marquee_offset(progress: f32, overflow: f32) -> f32 {
    let elapsed = progress * title_marquee_duration(overflow);
    -((elapsed - TITLE_MARQUEE_INITIAL_PAUSE) * TITLE_MARQUEE_SPEED).clamp(0., overflow)
}

struct SessionDrag {
    session_id: String,
    workspace_id: String,
    title: String,
}

struct SessionDragPreview(String);

impl Render for SessionDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        div()
            .debug_selector(|| "session-drag-preview".into())
            .max_w(px(SIDEBAR_WIDTH - 28.))
            .rounded(px(8.))
            .bg(palette.surface_bg)
            .border_1()
            .border_color(palette.control_border)
            .shadow_md()
            .px_2()
            .py_1()
            .text_color(palette.text_primary)
            .child(Label::new(self.0.clone()).text_size(px(13.)).truncate())
    }
}

impl TetherWindow {
    pub(super) fn locate_active_session(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(row) = self.state.active() else {
            return false;
        };
        let (id, workspace_id) = (row.session.id.clone(), row.session.workspace_id.clone());
        self.expand_session_workspace(&workspace_id);
        if self.view == View::BrainWeb {
            self.web_sessions_collapsed = false;
        } else if !self.session_list_visible() {
            self.show_sessions_in_sidebar = true;
        }
        self.locate_scroll_target = Some(id.clone());
        self.located_session = Some(id);
        self.locate_generation = self.locate_generation.wrapping_add(1);
        let timer = cx.background_executor().timer(SESSION_LOCATE_FLASH);
        self.locate_timer = Some(cx.spawn(async move |view, cx| {
            timer.await;
            let _ = view.update(cx, |view, cx| {
                view.located_session = None;
                cx.notify();
            });
        }));
        cx.notify();
        true
    }

    pub(super) fn expand_session_workspace(&mut self, workspace_id: &str) {
        let workspace_expanded = self.collapsed_workspaces.remove(workspace_id);
        let group_expanded = self
            .state
            .workspaces
            .iter()
            .find(|workspace| workspace.id == workspace_id)
            .and_then(|workspace| workspace.group_id.as_ref())
            .is_some_and(|group_id| self.collapsed_workspace_groups.remove(group_id));
        if workspace_expanded || group_expanded {
            self.persist_sidebar_collapse();
        }
    }

    pub(super) fn promote_workspace_session(&mut self, session_id: &str) -> bool {
        let Some(workspace_id) = self
            .state
            .sessions
            .iter()
            .find(|row| row.session.id == session_id)
            .map(|row| &row.session.workspace_id)
        else {
            return false;
        };
        let order = self
            .workspace_session_order
            .entry(workspace_id.clone())
            .or_default();
        let mut siblings: Vec<_> = self
            .state
            .sessions
            .iter()
            .map(|row| &row.session)
            .filter(|session| &session.workspace_id == workspace_id && session.id != session_id)
            .collect();
        sort_workspace_sessions(&mut siblings, SessionSortMode::Manual, order);
        let next: Vec<_> = std::iter::once(session_id.to_owned())
            .chain(siblings.into_iter().map(|session| session.id.clone()))
            .collect();
        if next == *order {
            return false;
        }
        *order = next;
        true
    }

    pub(super) fn session_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let selected = self.state.active().map(|row| &row.session);
        let selected_id = selected.map(|session| session.id.as_str());
        let highlight_selection = self.conversation_visible();
        let pending_sessions: HashSet<_> = self
            .state
            .sessions
            .iter()
            .filter(|row| row.pending_question.is_some())
            .map(|row| row.session.id.as_str())
            .collect();
        let pending_approvals: HashSet<_> = self
            .state
            .sessions
            .iter()
            .filter(|row| row.pending_approval.is_some())
            .map(|row| row.session.id.as_str())
            .collect();
        let sessions_by_workspace = grouped_workspace_sessions(
            self.state.sessions.iter().map(|row| &row.session),
            self.session_sort_mode,
            &self.workspace_session_order,
        );
        if let Some(selected) =
            selected.filter(|session| !self.collapsed_workspaces.contains(&session.workspace_id))
        {
            let id = &selected.workspace_id;
            let selected_index = sessions_by_workspace[id.as_str()]
                .iter()
                .position(|session| session.id == selected.id);
            let limit = self
                .workspace_session_limits
                .get(id)
                .copied()
                .unwrap_or(WORKSPACE_SESSION_PAGE);
            let visible_count = workspace_session_limit(limit, selected_index);
            if visible_count > limit {
                self.workspace_session_limits
                    .insert(id.clone(), visible_count);
            }
        }
        let mut rows = Vec::new();
        let mut locate_index = None;
        for group in std::iter::once(None).chain(self.state.workspace_groups.iter().map(Some)) {
            let group_id = group.map(|group| group.id.as_str());
            let indent = if group.is_some() { 10. } else { 0. };
            if let Some(group) = group {
                let collapsed = self.collapsed_workspace_groups.contains(&group.id);
                rows.push(
                    div()
                        .when(!rows.is_empty(), |row| row.pt(px(14.)))
                        .child(self.workspace_group_header(group, collapsed, window, cx))
                        .into_any_element(),
                );
                if collapsed {
                    continue;
                }
            }
            let workspaces = self
                .state
                .workspaces
                .iter()
                .filter(|workspace| workspace.group_id.as_deref() == group_id);
            for (index, workspace) in workspaces.enumerate() {
                let id = &workspace.id;
                let sessions = sessions_by_workspace
                    .get(id.as_str())
                    .map_or(&[][..], Vec::as_slice);
                let collapsed = self.collapsed_workspaces.contains(id);
                let activity = collapsed
                    .then(|| {
                        workspace_activity_indicator(
                            sessions,
                            &pending_sessions,
                            &pending_approvals,
                            palette,
                        )
                    })
                    .flatten();
                let spacing = match (index, group.is_some()) {
                    (0, false) => 0.,
                    (0, true) => 4.,
                    (_, false) => 16.,
                    (_, true) => 10.,
                };
                rows.push(
                    div()
                        .id(SharedString::from(id.clone()))
                        .pl(px(indent))
                        .pt(px(spacing))
                        .child(self.workspace_header(workspace, collapsed, activity, window, cx))
                        .into_any_element(),
                );
                if collapsed {
                    continue;
                }
                let visible_count = self
                    .workspace_session_limits
                    .get(id)
                    .copied()
                    .unwrap_or(WORKSPACE_SESSION_PAGE);
                for session in sessions.iter().take(visible_count) {
                    if self.locate_scroll_target.as_deref() == Some(session.id.as_str()) {
                        locate_index = Some(rows.len());
                    }
                    rows.push(
                        div()
                            .pl(px(indent + 10.))
                            .pt(px(2.))
                            .child(self.session_row(
                                session,
                                highlight_selection && selected_id == Some(session.id.as_str()),
                                pending_sessions.contains(session.id.as_str()),
                                pending_approvals.contains(session.id.as_str()),
                                window,
                                cx,
                            ))
                            .into_any_element(),
                    );
                }
                if sessions.len() > visible_count {
                    let remaining = sessions.len() - visible_count;
                    let id = id.clone();
                    let label = format!("展开更多（剩余 {remaining} 条）");
                    rows.push(
                        div()
                            .id(SharedString::from(format!("workspace-page:{id}")))
                            .pl(px(indent + 14.))
                            .pt(px(2.))
                            .child(
                                Button::new("workspace-show-more")
                                    .ghost()
                                    .small()
                                    .text_color(palette.text_secondary)
                                    .accessibility_label(label.clone())
                                    .child(
                                        Label::new(label)
                                            .text_size(px(11.5))
                                            .text_color(palette.text_secondary),
                                    )
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.workspace_session_limits.insert(
                                            id.clone(),
                                            visible_count + WORKSPACE_SESSION_PAGE,
                                        );
                                        cx.notify();
                                    })),
                            )
                            .into_any_element(),
                    );
                }
            }
            if group.is_none()
                && !self.state.workspace_groups.is_empty()
                && self.is_sidebar_dragging(super::workspace::SidebarDragKind::Workspace, cx)
            {
                rows.push(self.top_level_workspace_drop(cx).into_any_element());
            }
        }
        if let Some(index) = locate_index {
            self.locate_scroll_target = None;
            if self.sidebar_scroll.bounds().size.height > Pixels::ZERO {
                self.sidebar_scroll.scroll_to_item(index);
            } else {
                let scroll = self.sidebar_scroll.clone();
                window.on_next_frame(move |window, _| {
                    scroll.scroll_to_item(index);
                    window.refresh();
                });
            }
        }
        v_flex()
            .w(px(SIDEBAR_WIDTH))
            .flex_shrink_0()
            .pt(px(CHROME_TOP + 12.))
            .bg(palette.sidebar_bg)
            .border_r_1()
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .h(px(36.))
                    .justify_between()
                    .px_4()
                    .pr(px(11.))
                    .child(
                        h_flex()
                            .when(self.show_sessions_in_sidebar, |title| {
                                title.child(
                                    icon_button(
                                        "restore-sidebar",
                                        AppIcon::PanelLeftClose,
                                        "恢复侧栏",
                                    )
                                    .size(px(20.))
                                    .on_click(cx.listener(
                                        |view, _, _, cx| {
                                            view.show_sessions_in_sidebar = false;
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                            .child(Label::new("会话").text_size(px(14.)).font_semibold()),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                icon_button(
                                    "locate-active-session",
                                    AppIcon::LocateFixed,
                                    "定位当前会话",
                                )
                                .text_color(palette.text_secondary)
                                .debug_selector(|| "locate-active-session".into())
                                .disabled(selected_id.is_none())
                                .on_click(cx.listener(
                                    |view, _, _, cx| {
                                        view.locate_active_session(cx);
                                    },
                                )),
                            )
                            .child(self.session_sort_control(cx))
                            .child(
                                icon_button(
                                    "new-workspace-group",
                                    AppIcon::Folders,
                                    "新建工作区分组",
                                )
                                .text_color(palette.text_secondary)
                                .debug_selector(|| "new-workspace-group".into())
                                .disabled(self.runtime.is_none())
                                .on_click(cx.listener(
                                    |view, _, window, cx| {
                                        view.edit_workspace_group(None, window, cx);
                                    },
                                )),
                            )
                            .child(
                                icon_button("add-workspace", AppIcon::FolderPlus, "添加工作区")
                                    .text_color(palette.text_secondary)
                                    .disabled(self.runtime.is_none())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.choose_workspace_directory(window, cx)
                                    })),
                            )
                            .child(
                                icon_button("new-session", AppIcon::Plus, "新建会话")
                                    .text_color(palette.text_secondary)
                                    .disabled(
                                        self.state.workspaces.is_empty() || self.runtime.is_none(),
                                    )
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.begin_session(window, cx)
                                    })),
                            ),
                    ),
            )
            .children(
                self.show_workspace_path
                    .then(|| self.workspace_path_input(cx)),
            )
            .children(
                self.workspace_group_edit
                    .as_ref()
                    .map(|_| self.workspace_group_editor(cx)),
            )
            .child(
                v_flex()
                    .id("sessions")
                    .debug_selector(|| "sidebar-scroll".into())
                    .flex_1()
                    .min_h_0()
                    .pt(px(8.))
                    .px(px(6.))
                    .pb_3()
                    .overflow_y_scroll()
                    .track_scroll(&self.sidebar_scroll)
                    .children(rows),
            )
    }

    fn session_sort_control(&self, cx: &Context<Self>) -> Stateful<Div> {
        let current = self.session_sort_mode;
        let view = cx.weak_entity();
        let overlay_view = view.clone();
        div()
            .id("session-sort-tooltip")
            .tooltip(|window, cx| {
                Tooltip::element(|_, _| Label::new("排序方式").into_any_element()).build(window, cx)
            })
            .child(
                Button::new("session-sort")
                    .ghost()
                    .size(px(28.))
                    .p_0()
                    .child(Icon::new(AppIcon::ArrowUpDown).size(px(15.)))
                    .accessibility_label("排序方式")
                    .debug_selector(|| "session-sort".into())
                    .text_color(Palette::current(cx).text_secondary)
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, cx| {
                        Self::clear_overlay_on_menu_release(view.clone(), "session-sort", cx);
                        for mode in SessionSortMode::ALL {
                            let view = view.clone();
                            let item = PopupMenuItem::new(mode.label())
                                .when(mode == current, |item| item.icon(Icon::new(AppIcon::Check)))
                                .on_click(move |_, _, cx| {
                                    let _ = view.update(cx, |view, cx| {
                                        view.session_sort_mode = mode;
                                        view.persist_session_order();
                                        cx.notify();
                                    });
                                });
                            menu = menu.item(item);
                        }
                        menu
                    })
                    .on_open_change(move |open, _, cx| {
                        let _ = overlay_view.update(cx, |view, cx| {
                            view.set_overlay_open("session-sort", *open, cx);
                        });
                    }),
            )
    }

    pub(super) fn toggle_workspace(&mut self, id: &str) {
        if !self.collapsed_workspaces.remove(id) {
            self.collapsed_workspaces.insert(id.into());
            self.workspace_session_limits.remove(id);
        }
        self.persist_sidebar_collapse();
    }

    fn reorder_workspace_session(
        &mut self,
        drag: &SessionDrag,
        workspace_id: &str,
        target_id: &str,
        cx: &mut Context<Self>,
    ) {
        if workspace_id != drag.workspace_id || target_id == drag.session_id {
            return;
        }
        let mut sessions = self
            .state
            .sessions
            .iter()
            .map(|row| &row.session)
            .filter(|session| session.workspace_id == drag.workspace_id)
            .collect::<Vec<_>>();
        sort_workspace_sessions(
            &mut sessions,
            self.session_sort_mode,
            self.workspace_session_order
                .get(&drag.workspace_id)
                .map_or(&[], Vec::as_slice),
        );
        let Some(from) = sessions
            .iter()
            .position(|session| session.id == drag.session_id)
        else {
            return;
        };
        let Some(to) = sessions.iter().position(|session| session.id == target_id) else {
            return;
        };
        let session = sessions.remove(from);
        sessions.insert(to, session);
        self.workspace_session_order.insert(
            drag.workspace_id.clone(),
            sessions
                .into_iter()
                .map(|session| session.id.clone())
                .collect(),
        );
        self.session_sort_mode = SessionSortMode::Manual;
        self.persist_session_order();
        cx.notify();
    }

    pub(super) fn session_replacement_candidates(&self, session: &Session) -> Vec<String> {
        let groups = grouped_workspace_sessions(
            self.state.sessions.iter().map(|row| &row.session),
            self.session_sort_mode,
            &self.workspace_session_order,
        );
        let siblings = &groups[session.workspace_id.as_str()];
        let index = siblings
            .iter()
            .position(|row| row.id == session.id)
            .unwrap();
        siblings[index + 1..]
            .iter()
            .copied()
            .chain(siblings[..index].iter().rev().copied())
            .chain(
                std::iter::once(None)
                    .chain(
                        self.state
                            .workspace_groups
                            .iter()
                            .map(|group| Some(group.id.as_str())),
                    )
                    .flat_map(|group_id| {
                        self.state.workspaces.iter().filter(move |workspace| {
                            workspace.group_id.as_deref() == group_id
                                && workspace.id != session.workspace_id
                        })
                    })
                    .filter_map(|workspace| groups.get(workspace.id.as_str()))
                    .flatten()
                    .copied(),
            )
            .map(|row| row.id.clone())
            .collect()
    }

    fn session_row(
        &self,
        session: &Session,
        selected: bool,
        pending_question: bool,
        pending_approval: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let status = match session.status {
            SessionStatus::Idle => "空闲",
            SessionStatus::Running => "运行中",
            SessionStatus::Completed => "已完成",
            SessionStatus::Failed => "失败",
            SessionStatus::Cancelled => "已取消",
        };
        let unread = if session.status == SessionStatus::Completed && session.unread {
            "，未读"
        } else {
            ""
        };
        let pending = if pending_question { "，待回答" } else { "" };
        let approval = if pending_approval { "，待确认" } else { "" };
        let label = format!(
            "{} · {} · {status}{unread}{pending}{approval}",
            session.title,
            self.session_badge_label(session)
        );
        let id: SharedString = session.id.clone().into();
        let row_id = SharedString::from(format!("session-row:{id}"));
        let menu_open = self.open_session_menu.as_deref() == Some(id.as_str());
        let (hovered, title_width, background) =
            window.with_element_namespace(row_id.clone(), |window| {
                let hovered = window.use_keyed_state("hovered", cx, |_, _| false);
                let title_width = window.use_keyed_state("title-width", cx, |_, _| Pixels::ZERO);
                let highlighted = *hovered.read(cx) || menu_open;
                let target = match (selected, highlighted) {
                    (true, true) => palette.selection().blend(palette.hover()),
                    (true, false) => palette.selection(),
                    (false, true) => palette.text_secondary.opacity(0.14),
                    (false, false) => transparent_black(),
                };
                let background =
                    transition("background", target, Transition::new(HOVER), window, cx);
                (hovered, title_width, background)
            });
        let shown_title: SharedString = session.title.replace(['\r', '\n'], " ").into();
        let title_size = px(13.);
        let mut font = window.text_style().font();
        font.weight = if selected {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        };
        let title = Label::new(shown_title.clone());
        let marquee = if *hovered.read(cx) && !cx.reduce_motion() && !cx.has_active_drag() {
            let runs = [TextRun {
                len: shown_title.len(),
                font: font.clone(),
                color: palette.text_primary,
                background_color: None,
                underline: None,
                strikethrough: None,
            }];
            let width = window
                .text_system()
                .shape_line(shown_title, title_size, &runs, None)
                .width();
            title_overflow(width, *title_width.read(cx)).map(|overflow| (width, overflow))
        } else {
            None
        };
        let title = div()
            .debug_selector(|| format!("session-title:{id}"))
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(17.))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(title_size)
            .line_height(px(17.))
            .font(font)
            .on_prepaint(move |bounds, _, cx| {
                title_width.update(cx, |width, cx| {
                    if *width != bounds.size.width {
                        *width = bounds.size.width;
                        cx.notify();
                    }
                });
            })
            .child(match marquee {
                Some((width, overflow)) => div()
                    .debug_selector(|| format!("session-title-marquee:{id}"))
                    .absolute()
                    .top_0()
                    .w(width + px(1.))
                    .child(title)
                    .with_animation(
                        "title-marquee",
                        Animation::new(Duration::from_secs_f32(title_marquee_duration(overflow)))
                            .repeat(),
                        move |title, progress| {
                            title.left(px(title_marquee_offset(progress, overflow)))
                        },
                    )
                    .into_any_element(),
                None => title.w_full().truncate().into_any_element(),
            });
        let indicator = session_indicator(session, pending_question, pending_approval);
        let show_actions = *hovered.read(cx) || menu_open;
        let show_brain = show_actions && Self::has_brain_source(session);
        let actions = show_actions.then(|| self.session_actions(session, menu_open, cx));
        let located = self.located_session.as_deref() == Some(&session.id);
        let select_session = || {
            let id = id.clone();
            cx.listener(move |view, _: &ClickEvent, window, cx| {
                view.select_session(id.as_str(), window, cx)
            })
        };
        let indicator_dot = indicator.map(|kind| {
            let (selector, dot) = match kind {
                SessionIndicator::WaitingQuestion => (
                    "session-pending-question",
                    running_dot(palette.status_warning, cx),
                ),
                SessionIndicator::WaitingApproval => (
                    "session-pending-approval",
                    running_dot(palette.status_warning, cx),
                ),
                SessionIndicator::Running => {
                    ("session-running-dot", running_dot(palette.status_ok, cx))
                }
                SessionIndicator::Failed => (
                    "session-failed-dot",
                    status_dot(palette.status_error).into_any_element(),
                ),
                SessionIndicator::CompletedUnread => (
                    "session-unread-dot",
                    status_dot(palette.md_link).into_any_element(),
                ),
            };
            h_flex()
                .id("session-indicator")
                .debug_selector(move || selector.into())
                .size(px(13.))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(dot)
                .on_click(select_session())
        });
        let select = Button::new("select-session")
            .custom(ButtonCustomVariant::new(cx).foreground(palette.text_primary))
            .flex_1()
            .min_w_0()
            .h_full()
            .pl(px(5.))
            .pr(px(5.))
            .cursor_pointer()
            .accessibility_label(label)
            .toggled(selected)
            .when(selected, |button| {
                button.debug_selector(|| "session-row-selected".into())
            })
            .child(
                h_flex()
                    .debug_selector(|| format!("session-content:{id}"))
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .debug_selector(|| format!("session-icons:{id}"))
                            .flex_shrink_0()
                            .items_center()
                            .child(self.runner_icon(&session.runner_id, px(13.5), cx)),
                    )
                    .child(title),
            )
            .on_click(select_session());
        h_flex()
            .id(row_id.clone())
            .debug_selector(|| row_id.to_string())
            .cursor_pointer()
            .h(px(32.))
            .rounded(px(7.))
            .bg(background)
            .border_1()
            .border_color(transparent_black())
            .relative()
            .on_hover(move |next, _, cx| {
                hovered.update(cx, |current, cx| {
                    if *current != *next {
                        *current = *next;
                        cx.notify();
                    }
                });
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let id = session.id.clone();
                    move |_, _, window, cx| {
                        cx.stop_propagation();
                        // 先处理已打开菜单收到的外部点击，再打开本行菜单。
                        let (view, id) = (cx.weak_entity(), id.clone());
                        window.defer(cx, move |_, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.open_session_menu = Some(id);
                                cx.notify();
                            });
                        });
                    }
                }),
            )
            .on_drag(
                SessionDrag {
                    session_id: session.id.clone(),
                    workspace_id: session.workspace_id.clone(),
                    title: session.title.clone(),
                },
                |drag, _, _, cx| cx.new(|_| SessionDragPreview(drag.title.clone())),
            )
            .drag_over::<SessionDrag>({
                let (id, workspace_id) = (session.id.clone(), session.workspace_id.clone());
                move |style, drag, _, _| {
                    if drag.workspace_id == workspace_id && drag.session_id != id {
                        style.border_color(palette.accent).bg(palette.selection())
                    } else {
                        style
                    }
                }
            })
            .on_drop(cx.listener({
                let (id, workspace_id) = (session.id.clone(), session.workspace_id.clone());
                move |view, drag: &SessionDrag, _, cx| {
                    view.reorder_workspace_session(drag, &workspace_id, &id, cx)
                }
            }))
            .child(select)
            .when(indicator_dot.is_some() || show_actions, |row| {
                row.child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(5.))
                        .pr(px(6.))
                        .when(show_brain, |tail| {
                            tail.child(
                                h_flex()
                                    .id("brain-badge")
                                    .debug_selector(|| format!("session-brain-badge:{id}"))
                                    .child(Self::brain_badge_icon(px(13.), cx))
                                    .on_click(select_session()),
                            )
                        })
                        .children(indicator_dot)
                        .children(actions),
                )
            })
            .children(self.plugin_tags(&session.id, None, cx))
            .when(located, |row| {
                let highlight = div()
                    .debug_selector(|| "session-locate-highlight".into())
                    .absolute()
                    .inset_0()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(palette.accent)
                    .bg(palette.selection());
                row.child(if cx.reduce_motion() {
                    highlight.into_any_element()
                } else {
                    highlight
                        .with_animation(
                            ("locate-flash", self.locate_generation),
                            Animation::new(SESSION_LOCATE_FLASH),
                            |highlight, progress| {
                                highlight
                                    .opacity((1. - progress) * (0.8 + 0.2 * (progress * 9.).cos()))
                            },
                        )
                        .into_any_element()
                })
            })
    }

    fn session_actions(
        &self,
        session: &Session,
        menu_open: bool,
        cx: &mut Context<Self>,
    ) -> Popover {
        let id: SharedString = session.id.clone().into();
        let external_id = session
            .external_session_id
            .clone()
            .filter(|id| !id.is_empty());
        let runner_id = session.runner_id.clone();
        let disabled = self.runtime.is_none() || session.status == SessionStatus::Running;
        let entries = self.plugin_menu_entries(false);
        let menu_key = SharedString::from(format!(
            "session-menu:{id}:{disabled}:{runner_id}:{external_id:?}:{entries:?}"
        ));
        let view = cx.weak_entity();
        let menu_id = id.clone();
        Popover::new("session-popover")
            // GPUI 用弹出层的顶边对齐触发按钮的底边。
            .anchor(Anchor::TopRight)
            .appearance(false)
            .overlay_closable(false)
            .open(menu_open)
            .trigger(
                icon_button("session-actions", AppIcon::EllipsisVertical, "更多操作")
                    .size(px(22.))
                    .text_color(Palette::current(cx).text_secondary)
                    .debug_selector(|| format!("session-actions:{id}")),
            )
            .on_open_change(cx.listener(move |view, open: &bool, window, cx| {
                if *open {
                    view.open_session_menu = Some(menu_id.to_string());
                } else if view.open_session_menu.as_deref() == Some(menu_id.as_str()) {
                    view.open_session_menu = None;
                    Self::restore_session_menu_focus(window, cx);
                }
                cx.notify();
            }))
            .content(move |_, window, cx| {
                let popover = cx.weak_entity();
                let menu = window
                    .use_keyed_state(menu_key.clone(), cx, |window, cx| {
                        let copy_item = |label: &'static str, icon, value: &str| {
                            let value = value.to_owned();
                            let view = view.clone();
                            PopupMenuItem::new(label).icon(Icon::new(icon)).on_click(
                                move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                                    let _ = view.update(cx, |view, cx| {
                                        view.toast(ToastKind::Success, format!("已{label}"), cx);
                                    });
                                },
                            )
                        };
                        let delete = PopupMenuItem::new("删除会话")
                            .icon(Icon::new(AppIcon::Trash2))
                            .disabled(disabled)
                            .on_click({
                                let (view, id) = (view.clone(), id.clone());
                                move |_, _, cx| {
                                    let _ = view.update(cx, |view, cx| {
                                        if let Some(runtime) = &view.runtime {
                                            match runtime.delete_session(id.as_str()) {
                                                Ok(()) => {
                                                    view.toast(ToastKind::Success, "已删除会话", cx)
                                                }
                                                Err(error) => view.toast(
                                                    ToastKind::Warning,
                                                    format!("删除会话失败：{error}"),
                                                    cx,
                                                ),
                                            }
                                        }
                                    });
                                }
                            });
                        let menu = PopupMenu::build(window, cx, |menu, _, _| {
                            let menu = super::plugin::append_plugin_menu(
                                menu,
                                &entries,
                                serde_json::json!({"session_id":id.as_str()}),
                                "session_menu",
                                &view,
                            );
                            let has_plugin_entries = !entries.is_empty();
                            let menu = if let Some(native_id) = external_id.as_deref() {
                                let copy_value = format_copyable_session_id(&runner_id, native_id);
                                menu.item(copy_item("复制会话 ID", AppIcon::Copy, &copy_value))
                            } else {
                                menu
                            };
                            let has_above = has_plugin_entries || external_id.is_some();
                            let menu = if has_above { menu.separator() } else { menu };
                            menu.item(delete)
                        });
                        window
                            .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                                let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                            })
                            .detach();
                        menu
                    })
                    .read(cx)
                    .clone();
                let focus = menu.focus_handle(cx);
                if !focus.contains_focused(window, cx) {
                    focus.focus(window, cx);
                }
                menu
            })
    }

    pub(super) fn restore_session_menu_focus(window: &mut Window, cx: &mut Context<Self>) {
        // 等点击的目标和菜单完成焦点更新，再把焦点交还输入框。
        let view = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            let _ = view.update(cx, |view, cx| {
                if view.open_session_menu.is_none()
                    && view.open_workspace_menu.is_none()
                    && view.open_workspace_group_menu.is_none()
                    && view.workspace_group_edit.is_none()
                {
                    view.focus_composer(window, cx);
                }
            });
        });
    }

    pub(super) fn runner_icon(&self, runner_id: &str, size: Pixels, cx: &App) -> AnyElement {
        super::model_picker::runner_icon(&self.state, runner_id, size, cx)
    }

    fn brain_badge_icon(size: Pixels, cx: &App) -> AnyElement {
        Icon::new(AppIcon::Brain)
            .size(size)
            .flex_shrink_0()
            .text_color(Palette::current(cx).brain_accent)
            .into_any_element()
    }

    fn has_brain_source(session: &Session) -> bool {
        session.has_brain_prompt || matches!(session.origin, SessionOrigin::Brain { .. })
    }

    fn session_badge_label(&self, session: &Session) -> String {
        let runner_name = self.state.runner_display_name(&session.runner_id);
        if Self::has_brain_source(session) {
            let source = match &session.origin {
                origin @ SessionOrigin::Brain { .. } => origin_label(origin),
                SessionOrigin::Local => "大脑指令".into(),
            };
            format!("{source} → {runner_name}")
        } else {
            runner_name.to_owned()
        }
    }

    pub(super) fn session_metadata(&self, session: &Session, cx: &App) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let mut label = self.session_badge_label(session);
        if let Some(model) = &session.model {
            label.push_str(" · ");
            label.push_str(model);
        }
        h_flex()
            .id("session-metadata")
            .debug_selector(|| "session-metadata".into())
            .role(Role::Group)
            .aria_label(label.clone())
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .min_w_0()
            .max_w(px(220.))
            .h(px(22.))
            .px_2()
            .gap(px(6.))
            .rounded(px(6.))
            .bg(palette.soft_bg)
            .when(Self::has_brain_source(session), |row| {
                row.child(Self::brain_badge_icon(px(13.5), cx)).child(
                    div()
                        .debug_selector(|| "session-source-arrow".into())
                        .flex_shrink_0()
                        .child(
                            Icon::new(AppIcon::ArrowRight)
                                .size(px(11.))
                                .text_color(palette.text_secondary),
                        ),
                )
            })
            .child(self.runner_icon(&session.runner_id, px(13.5), cx))
            .when_some(session.model.clone(), |row, model| {
                row.child(Label::new("·").text_color(palette.text_secondary))
                    .child(
                        Label::new(model)
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(palette.text_secondary),
                    )
            })
    }

    pub(super) fn draft(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        self.drafts
            .entry(id.into())
            .or_insert_with(|| {
                let input = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(1, 5)
                        .submit_on_enter(true)
                        .placeholder("输入消息…")
                });
                let focus = input.read(cx).focus_handle(cx);
                cx.on_focus(&focus, window, |_, _, cx| cx.notify()).detach();
                cx.on_blur(&focus, window, |_, _, cx| cx.notify()).detach();
                cx.observe(&input, |_, _, cx| cx.notify()).detach();
                let id = id.to_owned();
                cx.subscribe_in(&input, window, move |view, input, event, window, cx| {
                    if view.composer_id() != Some(id.as_str()) {
                        return;
                    }
                    match event {
                        InputEvent::Change => cx.notify(),
                        InputEvent::PressEnter {
                            secondary: false,
                            shift: false,
                        } => {
                            let composing = input.update(cx, |input, cx| {
                                input.marked_text_range(window, cx).is_some()
                            });
                            if !composing {
                                view.submit_prompt(window, cx);
                            }
                        }
                        _ => {}
                    }
                })
                .detach();
                input
            })
            .clone()
    }

    pub(super) fn select_session(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        let switched = self.state.active().is_none_or(|row| row.session.id != id);
        let unread = match self.state.select(runtime, id) {
            Ok(unread) => unread,
            Err(error) => {
                self.toast(ToastKind::Warning, format!("打开会话失败：{error}"), cx);
                return;
            }
        };
        if let Some(workspace_id) = self
            .state
            .active()
            .map(|row| row.session.workspace_id.clone())
        {
            self.expand_session_workspace(&workspace_id);
        }
        if unread {
            self.record_session_reading_anchor(id, ReadingAnchor::Latest, cx);
        }
        if switched || unread {
            self.session_viewports.remove(id);
        }
        self.show_view(View::Command, window, cx);
    }

    pub(super) fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.composer_id().map(str::to_owned) else {
            return;
        };
        #[cfg(target_os = "macos")]
        crate::webview::ensure_gpui_first_responder(window);
        self.draft(&id, window, cx)
            .update(cx, |input, cx| input.focus(window, cx));
    }

    pub(super) fn conversation(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        self.prepare_question_draft(window, cx);
        self.refresh_slash_composer(window, cx);
        let viewport = self.state.active().map(|row| {
            let id = &row.session.id;
            self.session_viewports
                .entry(id.clone())
                .or_insert_with(|| {
                    SessionViewport::new(
                        self.session_reading_anchors
                            .get(id)
                            .cloned()
                            .unwrap_or(ReadingAnchor::Latest),
                    )
                })
                .clone()
        });
        let Some(id) = self.composer_id().filter(|_| self.runtime.is_some()) else {
            return self.empty_console(cx);
        };
        let timeline_scroll = viewport
            .as_ref()
            .map_or_else(ScrollHandle::new, |viewport| {
                viewport.timeline_scroll.clone()
            });
        let row = self.state.active();
        let session = row.map(|row| &row.session);
        let runner = self.composer_runner(id);
        let palette = Palette::current(cx);
        let input = &self.drafts[id];
        let input_state = input.read(cx);
        let focused = input_state.focus_handle(cx).is_focused(window);
        let running = session.is_some_and(|session| session.status == SessionStatus::Running);
        let supports_images = runner.is_some_and(|runner| runner.supports_images);
        let images = self
            .draft_images
            .get(id)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let (model, thinking_level) = if let Some(session) = session {
            (session.model.as_deref(), session.thinking_level.as_deref())
        } else {
            let options = &self.session_draft.as_ref().unwrap().options;
            (options.model.as_deref(), options.thinking_level.as_deref())
        };
        let missing = if running {
            None
        } else {
            missing_composer_requirement(runner, model, thinking_level, session.is_none())
        };
        let has_draft = !input_state.value().trim().is_empty() || !images.is_empty();
        let can_send = missing.is_none() && has_draft && (supports_images || images.is_empty());
        let workspace = session
            .and_then(|session| {
                self.state
                    .workspaces
                    .iter()
                    .find(|workspace| workspace.id == session.workspace_id)
            })
            .map(|workspace| workspace.path.as_path());
        let visible_turns = self
            .session_turn_limits
            .get(id)
            .copied()
            .unwrap_or(SESSION_TURN_PAGE);
        let all_events = row.map_or(&[][..], |row| row.events());
        let show_thinking = running
            && row.is_some_and(|row| {
                row.pending_question.is_none() && row.pending_approval.is_none()
            })
            && all_events
                .last()
                .is_none_or(|event| matches!(event.kind, SessionEventKind::Prompt { .. }));
        let mut minimap_cache = self.turn_minimap.borrow_mut();
        let (starts, minimap_items) = minimap_cache.update(
            id,
            all_events,
            row.and_then(|row| row.take_timeline_change()),
        );
        let total_turns = starts.len();
        let show_minimap = total_turns >= 2;
        let (visible_turns, target_turn, tail_padding) = viewport
            .as_ref()
            .map_or((visible_turns, None, px(0.)), |viewport| {
                viewport.prepare(all_events, starts, visible_turns)
            });
        let (events, earlier_turns) = recent_session_events(all_events, starts, visible_turns);
        let mut turn_starts = starts[earlier_turns..].iter().copied().peekable();
        let first_event = all_events.len() - events.len();
        let mut turn_children = Vec::new();
        let mut has_reply = false;
        let latest_request = events.last().and_then(|event| event.request_id.as_deref());
        let mut items = Vec::new();
        let message_menu = std::rc::Rc::new(self.plugin_menu_entries(true));
        let mut remaining = events;
        while let Some((event, rest)) = remaining.split_first() {
            let index = events.len() - remaining.len();
            if turn_starts.next_if_eq(&(first_event + index)).is_some() {
                // 连续的思考与工具调用可能合并成一个时间线条目。
                turn_children.push((
                    event.id.clone(),
                    items.len() + usize::from(earlier_turns > 0),
                ));
            }
            if index == 0
                || events[index - 1].request_id != event.request_id
                || (event.request_id.is_none()
                    && matches!(event.kind, SessionEventKind::Prompt { .. }))
            {
                has_reply = false;
            }
            if matches!(&event.kind, SessionEventKind::AssistantDelta { text } if !text.trim().is_empty())
            {
                has_reply = true;
            }
            let live = running && event.request_id.as_deref() == latest_request;
            let item = if let Some(run) = process_run(remaining) {
                remaining = &remaining[run.events.len()..];
                let at_tail = remaining.is_empty();
                if run.events.len() == 1 && run.thought_count == 1 {
                    self.process_item(event, live, at_tail, false, window, cx)
                } else {
                    self.process_group(run, live, at_tail, window, cx)
                }
            } else {
                remaining = rest;
                self.event(
                    event,
                    EventPosition {
                        first: index == 0,
                        has_reply,
                    },
                    workspace,
                    cx,
                )
            };
            let item = if let Some(request) = event.request_id.as_deref().filter(|request| {
                remaining
                    .first()
                    .and_then(|next| next.request_id.as_deref())
                    != Some(*request)
            }) {
                let tags = self.plugin_tags(id, Some(request), cx);
                item.when(!tags.is_empty(), |el| {
                    el.child(h_flex().flex_wrap().gap_1().children(tags))
                })
            } else {
                item
            };
            if message_menu.is_empty() {
                items.push(item.into_any_element());
            } else {
                let view = cx.weak_entity();
                let role = if matches!(event.kind, SessionEventKind::Prompt { .. }) {
                    "user"
                } else {
                    "assistant"
                };
                let payload =
                    serde_json::json!({"session_id":id,"request_id":event.request_id,"role":role});
                let key = SharedString::from(format!("message-menu/{}", event.id));
                let entries = message_menu.clone();
                let menu =
                    move |menu: PopupMenu, window: &mut Window, cx: &mut Context<PopupMenu>| {
                        let mut payload = payload.clone();
                        payload["selected_text"] =
                            gpui_kit::base::TextSelection::selected_text(window, cx).into();
                        TetherWindow::clear_overlay_on_menu_release(view.clone(), key.clone(), cx);
                        let _ = view.update(cx, |v, cx| v.set_overlay_open(key.clone(), true, cx));
                        super::plugin::append_plugin_menu(
                            menu,
                            &entries,
                            payload,
                            "message_menu",
                            &view,
                        )
                    };
                let actions = icon_button("message-actions", AppIcon::Ellipsis, "更多消息操作")
                    .dropdown_menu(menu.clone());
                let item = item.group("plugin-message").child(
                    h_flex()
                        .justify_end()
                        .invisible()
                        .group_hover("plugin-message", |el| el.visible())
                        .child(actions),
                );
                items.push(item.context_menu(menu).into_any_element());
            }
        }
        let stop = || {
            icon_button("stop-prompt", AppIcon::Square, "停止")
                .disabled(row.is_some_and(|row| row.stopping))
                .on_click(cx.listener(|view, _, _, cx| view.cancel_session(cx)))
        };
        let show_stop_as_primary = running && !has_draft;
        let supports_steer = runner.is_some_and(|runner| runner.supports_steer);
        let send = if show_stop_as_primary {
            stop()
        } else {
            let tooltip = missing.unwrap_or(if !supports_images && !images.is_empty() {
                "移除图片后发送"
            } else if running {
                follow_up_tooltip(self.follow_up_mode, supports_steer)
            } else {
                "发送"
            });
            icon_button("send-prompt", AppIcon::ArrowUp, tooltip)
                .disabled(!can_send)
                .on_click(cx.listener(|view, _, window, cx| view.submit_prompt(window, cx)))
        };
        let extra_actions = (running && has_draft).then(|| {
            let (alternate, label) = match self.follow_up_mode {
                FollowUpMode::Steer => (FollowUpMode::Queue, "排队"),
                FollowUpMode::Queue => (FollowUpMode::Steer, "插话"),
            };
            [
                Button::new("composer-alternate")
                    .ghost()
                    .small()
                    .h(px(28.))
                    .px_1p5()
                    .label(label)
                    .tooltip(follow_up_tooltip(alternate, supports_steer))
                    .disabled(!can_send)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.submit_prompt_in_mode(alternate, window, cx);
                    }))
                    .debug_selector(|| "composer-alternate".into())
                    .flex_shrink_0(),
                stop()
                    .debug_selector(|| "composer-stop".into())
                    .flex_shrink_0(),
            ]
        });
        let send = quiet_button(
            send,
            "composer-action-hover",
            if can_send {
                (palette.accent, palette.accent_foreground)
            } else {
                (palette.inset_bg, palette.text_secondary)
            },
            window,
            cx,
        );
        let attach = icon_button(
            "attach-images",
            AppIcon::Image,
            if supports_images {
                "添加图片"
            } else {
                "当前执行器不支持图片"
            },
        )
        .disabled(!supports_images)
        .on_click(cx.listener(|view, _, window, cx| view.choose_images(window, cx)));
        let thumbnails = (!images.is_empty()).then(|| {
            h_flex()
                .flex_wrap()
                .gap_2()
                .px(px(10.))
                .pt_1()
                .pb_1()
                .children(images.iter().enumerate().map(|(index, image)| {
                    div()
                        .relative()
                        .size(px(56.))
                        .rounded(px(8.))
                        .overflow_hidden()
                        .bg(palette.inset_bg)
                        .child({
                            let key = ThumbnailKey {
                                path: image.path.clone(),
                                size: ThumbnailSize::Composer,
                            };
                            let fallback = self.thumbnails.borrow().failed(&key).then(|| {
                                h_flex()
                                    .size_full()
                                    .justify_center()
                                    .text_color(palette.text_secondary)
                                    .child(Icon::new(AppIcon::Image).size(px(16.)))
                                    .into_any_element()
                            });
                            self.attachment_thumbnail(key, fallback, cx)
                        })
                        .child(
                            div().absolute().top(px(2.)).right(px(2.)).child(
                                icon_button(("remove-image", index), AppIcon::Close, "移除图片")
                                    .size(px(18.))
                                    .bg(palette.surface_bg)
                                    .on_click(cx.listener({
                                        let session_id = id.to_owned();
                                        let path = image.path.clone();
                                        move |view, _, _, cx| {
                                            if let Some(images) =
                                                view.draft_images.get_mut(&session_id)
                                            {
                                                images.retain(|image| image.path != path);
                                                cx.notify();
                                            }
                                        }
                                    })),
                            ),
                        )
                }))
        });
        let timeline_content = v_flex()
            .w_full()
            .max_w(px(READING_WIDTH))
            .mx_auto()
            .when(earlier_turns > 0, |timeline| {
                let session_id = id.to_owned();
                timeline.child(
                    Button::new("timeline-load-earlier")
                        .ghost()
                        .small()
                        .self_center()
                        .mb_3()
                        .text_color(palette.text_secondary)
                        .label(format!("加载更早的对话（剩余 {earlier_turns} 轮）"))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.session_turn_limits
                                .insert(session_id.clone(), visible_turns + SESSION_TURN_PAGE);
                            if let Some(viewport) = view.session_viewports.get(&session_id) {
                                viewport.browse_history();
                            }
                            cx.notify();
                        })),
                )
            })
            .children(items)
            .when(show_thinking, |timeline| {
                timeline.child(
                    h_flex()
                        .debug_selector(|| "timeline-thinking".into())
                        .mt_3()
                        .items_center()
                        .gap_2()
                        .child(running_dot(palette.accent, cx))
                        .child(
                            Label::new("正在思考…")
                                .text_sm()
                                .text_color(palette.text_secondary),
                        ),
                )
            })
            .children(row.and_then(|row| row.save_error.as_ref()).map(|error| {
                Label::new(format!("保存结果失败：{error}"))
                    .mt_3()
                    .text_sm()
                    .text_color(cx.theme().danger)
            }))
            .child(div().pt_4().child(div().h(tail_padding)));
        let timeline_content =
            timeline_content.when_some(viewport.as_ref(), |timeline, viewport| {
                viewport.measure_timeline(
                    timeline,
                    turn_children,
                    earlier_turns..total_turns,
                    target_turn,
                    id,
                    cx,
                )
            });
        let minimap = viewport.as_ref().filter(|_| show_minimap);
        let view = cx.entity().downgrade();
        let toast = self.toast_element(false, window, cx);
        let composer_gutter = if self.effective_right_panel_mode(window) == RightPanelMode::Docked
            && self.plugin_panel_visible(window)
        {
            let main_width =
                window.viewport_size().width - px(RAIL_WIDTH + SIDEBAR_WIDTH + PLUGIN_PANEL_WIDTH);
            // 停靠后的窄主区优先给同一行的工作区和发送控件保留空间。
            ((main_width - px(232.)) / 2.).clamp(px(10.), px(24.))
        } else {
            px(24.)
        };
        let timeline = v_flex().relative().flex_1().min_h_0();
        #[cfg(target_os = "macos")]
        let timeline = timeline.child({
            let host = self.embed_webviews.clone();
            let scroll = timeline_scroll.clone();
            gpui_kit::canvas(
                |_, _, _| (),
                move |_, (), _, _| {
                    host.borrow_mut().set_viewport(scroll.bounds());
                },
            )
            .absolute()
        });
        v_flex()
            .flex_1()
            .min_h_0()
            .on_drop(cx.listener(|view, paths: &ExternalPaths, window, cx| {
                if let Some(id) = view.composer_id() {
                    view.import_images(
                        id.to_owned(),
                        paths
                            .paths()
                            .iter()
                            .cloned()
                            .map(AttachmentSource::File)
                            .collect(),
                        window,
                        cx,
                    );
                }
            }))
            .child(
                timeline
                    .child(
                        div()
                            .id(SharedString::from(format!("timeline:{id}")))
                            .track_focus(&self.timeline_focus)
                            .debug_selector(|| "timeline".into())
                            .flex_1()
                            .min_h_0()
                            .px_6()
                            .when(show_minimap, |timeline| timeline.pl(px(36.)))
                            .pt_5()
                            .overflow_y_scroll()
                            .track_scroll(&timeline_scroll)
                            .child(timeline_content),
                    )
                    .children(minimap.map(|viewport| {
                        let turns = minimap_items
                            .iter()
                            .zip(starts.iter().map(|&start| all_events[start].id.as_str()));
                        viewport.rail(id, turns, earlier_turns, palette, window, cx)
                    })),
            )
            .child(
                v_flex()
                    .px(composer_gutter)
                    .pb(px(28.))
                    .flex_shrink_0()
                    .max_h_full()
                    .children(
                        row.and_then(|row| row.pending_question.as_ref())
                            .map(|question| self.question_card(question, palette, cx)),
                    )
                    .children(
                        row.filter(|row| !row.queued.is_empty())
                            .map(|row| Self::queued_prompts(id, &row.queued, running, palette, cx)),
                    )
                    .children(
                        row.and_then(|row| row.pending_approval.as_ref())
                            .map(|approval| self.approval_card(approval, palette, cx)),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .flex_shrink_0()
                            .child(
                                v_flex()
                                    .debug_selector(|| "composer".into())
                                    .w_full()
                                    .max_w(px(READING_WIDTH))
                                    .min_h(px(48.))
                                    .mx_auto()
                                    .pb(px(5.))
                                    .rounded(px(13.))
                                    .border_1()
                                    .border_color(if focused {
                                        palette.accent
                                    } else {
                                        palette.control_border
                                    })
                                    .bg(palette.surface_bg)
                                    .when(!cx.theme().is_dark(), |el| el.shadow_sm())
                                    .capture_action(cx.listener(
                                        |view, action: &Enter, window, cx| {
                                            if !action.secondary && !action.shift {
                                                view.slash_action(SlashAction::Accept, window, cx);
                                            }
                                        },
                                    ))
                                    .capture_action(cx.listener(
                                        |view, _: &IndentInline, window, cx| {
                                            view.slash_action(SlashAction::Accept, window, cx);
                                        },
                                    ))
                                    .capture_action(cx.listener(|view, _: &MoveUp, window, cx| {
                                        view.slash_action(SlashAction::MoveUp, window, cx);
                                    }))
                                    .capture_action(cx.listener(
                                        |view, _: &MoveDown, window, cx| {
                                            view.slash_action(SlashAction::MoveDown, window, cx);
                                        },
                                    ))
                                    .capture_action(cx.listener(|view, _: &Escape, window, cx| {
                                        view.slash_action(SlashAction::Dismiss, window, cx);
                                    }))
                                    .on_action(|action: &Enter, _, cx| {
                                        if !action.secondary && !action.shift {
                                            // Textarea 已发出提交事件，消费按键以避免系统再插入换行。
                                            cx.stop_propagation();
                                        }
                                    })
                                    .capture_action({
                                        let session_id = id.to_owned();
                                        move |_: &Paste, window, cx| {
                                            let sources = attachments::from_clipboard(cx);
                                            if !sources.is_empty()
                                                && view
                                                    .update(cx, |view, cx| {
                                                        view.import_images(
                                                            session_id.clone(),
                                                            sources,
                                                            window,
                                                            cx,
                                                        );
                                                    })
                                                    .is_ok()
                                            {
                                                cx.stop_propagation();
                                            }
                                        }
                                    })
                                    .children(thumbnails)
                                    .child(
                                        div()
                                            .px(px(10.))
                                            .pt(px(9.))
                                            .pb(px(4.))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|view, _, window, cx| {
                                                    view.focus_composer(window, cx);
                                                }),
                                            )
                                            .child(
                                                Textarea::new(input)
                                                    .appearance(false)
                                                    .w_full()
                                                    .min_w_0()
                                                    .aria_label("输入消息"),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .px(px(10.))
                                            .child(
                                                h_flex()
                                                    .min_w_0()
                                                    .gap_1()
                                                    .child(attach.flex_shrink_0())
                                                    .children(
                                                        session
                                                            .is_none()
                                                            .then(|| {
                                                                self.composer_workspace(id, cx)
                                                            })
                                                            .flatten(),
                                                    ),
                                            )
                                            .child(
                                                h_flex()
                                                    .min_w_0()
                                                    .gap_1()
                                                    .child(
                                                        self.composer_options(
                                                            id, session, runner, cx,
                                                        ),
                                                    )
                                                    .children(extra_actions.into_iter().flatten())
                                                    .child(send.flex_shrink_0().debug_selector(
                                                        || "composer-action".into(),
                                                    )),
                                            ),
                                    ),
                            )
                            .children(self.slash_popup(window, cx)),
                    )
                    .children(self.composer_footer(cx))
                    .relative()
                    .children(toast.map(|toast| {
                        div()
                            .absolute()
                            .right(px(21.))
                            .bottom_full()
                            .mb_6()
                            .child(toast)
                    })),
            )
    }

    fn queued_prompts(
        session_id: &str,
        queued: &[QueuedPrompt],
        running: bool,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let session_id = SharedString::from(session_id.to_owned());
        v_flex()
            .debug_selector(|| "composer-queue".into())
            .flex_shrink_0()
            .w_full()
            .max_w(px(READING_WIDTH))
            .mx_auto()
            .mb_2()
            .px(px(10.))
            .py_1()
            .rounded(px(8.))
            .border_1()
            .border_color(palette.hairline)
            .bg(palette.surface_bg)
            .child(
                h_flex()
                    .h(px(24.))
                    .justify_between()
                    .child(
                        Label::new("待发队列")
                            .text_xs()
                            .text_color(palette.text_secondary),
                    )
                    .children((!running).then(|| {
                        let session_id = session_id.clone();
                        Button::new("resume-queued-prompt")
                            .ghost()
                            .small()
                            .h(px(22.))
                            .label("发送下一条")
                            .debug_selector(|| "resume-queued-prompt".into())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if let Some(runtime) = &view.runtime {
                                    if let Err(error) = runtime.resume_queued_prompt(&session_id) {
                                        view.toast(
                                            ToastKind::Warning,
                                            format!("待发消息发送失败：{error}"),
                                            cx,
                                        );
                                    }
                                }
                            }))
                    })),
            )
            .child(
                v_flex()
                    .id("composer-queue-items")
                    .max_h(px(96.))
                    .overflow_y_scroll()
                    .children(queued.iter().enumerate().map(|(index, prompt)| {
                        let summary = prompt
                            .text
                            .lines()
                            .map(str::trim)
                            .find(|line| !line.is_empty());
                        let session_id = session_id.clone();
                        let queued_id = SharedString::from(prompt.id.clone());
                        h_flex()
                            .id(queued_id.clone())
                            .h(px(24.))
                            .gap_2()
                            .child(
                                Label::new(summary.unwrap_or("图片消息").to_owned())
                                    .id("summary")
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs(),
                            )
                            .children((!prompt.images.is_empty()).then(|| {
                                Label::new(format!("{} 张图片", prompt.images.len()))
                                    .id("image-count")
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .flex_shrink_0()
                            }))
                            .child(
                                icon_button(
                                    SharedString::from(format!("remove-queued-prompt/{queued_id}")),
                                    AppIcon::Close,
                                    "移除待发消息",
                                )
                                .size(px(22.))
                                .accessibility_label(format!("移除第 {} 条待发消息", index + 1))
                                .debug_selector(move || format!("remove-queued-prompt:{index}"))
                                .flex_shrink_0()
                                .on_click(cx.listener(
                                    move |view, _, _, _| {
                                        if let Some(runtime) = &view.runtime {
                                            runtime.remove_queued_prompt(&session_id, &queued_id);
                                        }
                                    },
                                )),
                            )
                    })),
            )
    }

    pub(super) fn composer_runner(&self, id: &str) -> Option<&RunnerInfo> {
        if let Some(draft) = self.session_draft.as_ref().filter(|draft| draft.id == id) {
            return self.draft_runner(draft);
        }
        let session = &self
            .state
            .sessions
            .iter()
            .find(|row| row.session.id == id)?
            .session;
        self.state
            .runners
            .iter()
            .find(|runner| runner.id == session.runner_id && runner.available)
    }

    fn choose_images(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(id) = self.composer_id() else {
            return;
        };
        let session_id = id.to_owned();
        let picker = cx.prompt_for_paths(attachments::picker_options());
        cx.spawn_in(window, async move |view, cx| {
            let result = picker
                .await
                .map_err(|error| error.to_string())
                .and_then(|paths| paths.map_err(|error| error.to_string()));
            let _ = view.update_in(cx, |view, window, cx| {
                if view.composer_id() == Some(session_id.as_str()) {
                    view.drafts[&session_id].update(cx, |input, cx| input.focus(window, cx));
                }
                match result {
                    Ok(Some(paths)) => view.import_images(
                        session_id,
                        paths.into_iter().map(AttachmentSource::File).collect(),
                        window,
                        cx,
                    ),
                    Ok(None) => {}
                    Err(error) => view.toast(
                        ToastKind::Warning,
                        format!("无法打开图片选择器：{error}"),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    fn import_images(
        &mut self,
        session_id: String,
        sources: Vec<AttachmentSource>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.drafts.contains_key(&session_id) {
            return;
        }
        if !self
            .composer_runner(&session_id)
            .is_some_and(|runner| runner.supports_images)
        {
            self.toast(ToastKind::Warning, "当前执行器不支持图片", cx);
            return;
        }
        let remaining = MAX_IMAGES - self.draft_images.get(&session_id).map_or(0, Vec::len);
        if remaining == 0 {
            self.toast(ToastKind::Warning, "每条消息最多添加 6 张图片", cx);
            return;
        }
        let save = cx.background_spawn(async move { attachments::save_images(sources, remaining) });
        cx.spawn_in(window, async move |view, cx| {
            let (mut images, mut warning) = save.await;
            let _ = view.update_in(cx, |view, _, cx| {
                if view.drafts.contains_key(&session_id) {
                    let draft = view.draft_images.entry(session_id.clone()).or_default();
                    let accepted = images.len().min(MAX_IMAGES - draft.len());
                    draft.extend(images.drain(..accepted));
                    if !images.is_empty() {
                        warning.get_or_insert("每条消息最多添加 6 张图片".into());
                    }
                    if let Some(warning) =
                        warning.filter(|_| view.composer_id() == Some(session_id.as_str()))
                    {
                        view.toast(ToastKind::Warning, warning, cx);
                    }
                    cx.notify();
                }
            });
            for image in images {
                let _ = fs::remove_file(image.path);
            }
        })
        .detach();
    }

    pub(super) fn submit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_prompt_in_mode(self.follow_up_mode, window, cx);
    }

    fn submit_prompt_in_mode(
        &mut self,
        mode: FollowUpMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(runtime), Some(id)) = (&self.runtime, self.composer_id()) else {
            return;
        };
        let session_id = id.to_owned();
        let input = &self.drafts[&session_id];
        let text = input.read(cx).value();
        let Some(row) = self.state.active() else {
            self.submit_new_session(&text, window, cx);
            return;
        };
        if row.session.status != SessionStatus::Running {
            if let Some(reason) = missing_composer_requirement(
                self.composer_runner(&session_id),
                row.session.model.as_deref(),
                row.session.thinking_level.as_deref(),
                false,
            ) {
                self.toast(ToastKind::Warning, reason, cx);
                return;
            }
        }
        let images = self
            .draft_images
            .get(&session_id)
            .cloned()
            .unwrap_or_default();
        if text.trim().is_empty() && images.is_empty() {
            return;
        }
        match runtime.submit_follow_up(&session_id, "你", text.as_str(), images, mode) {
            Ok(outcome) => {
                if matches!(outcome, FollowUpOutcome::Started { .. }) {
                    let row = self.state.active_mut().unwrap();
                    row.session.status = SessionStatus::Running;
                    row.save_error = None;
                }
                self.draft_images.remove(&session_id);
                input.update(cx, |state, cx| {
                    state.set_value("", window, cx);
                    state.focus(window, cx);
                });
                if let Some(viewport) = self.session_viewports.get(&session_id) {
                    viewport.scroll_to_latest();
                }
                cx.notify();
            }
            Err(error) => self.toast(ToastKind::Warning, format!("发送失败：{error}"), cx),
        }
    }

    fn cancel_session(&mut self, cx: &mut Context<Self>) {
        let (Some(runtime), Some(row)) = (&self.runtime, self.state.active_mut()) else {
            return;
        };
        if !row.stopping && row.session.status == SessionStatus::Running {
            if runtime.cancel_session(&row.session.id) {
                row.stopping = true;
                cx.notify();
            } else {
                self.toast(ToastKind::Warning, "当前请求已结束", cx);
            }
        }
    }

    pub(super) fn open_terminal(&mut self, cx: &mut Context<Self>) {
        let (Some(runtime), Some(row)) = (&self.runtime, self.state.active()) else {
            return;
        };
        let Some(command) = runtime.terminal_handoff_command(&row.session.id) else {
            let message = if row.session.external_session_id.is_some() {
                "当前会话无法在系统终端接管"
            } else if row.session.status == SessionStatus::Running {
                "会话正在启动，请稍后打开终端"
            } else {
                "先发送一条消息以启动终端会话"
            };
            self.toast(ToastKind::Warning, message, cx);
            return;
        };
        let open = cx.background_spawn(async move { terminal::open(&command) });
        cx.spawn(async move |view, cx| {
            let result = open.await;
            let _ = view.update(cx, |view, cx| match result {
                Ok(()) => view.toast(ToastKind::Success, "已在系统终端打开会话", cx),
                Err(error) => {
                    view.toast(ToastKind::Warning, format!("打开系统终端失败：{error}"), cx)
                }
            });
        })
        .detach();
    }

    fn event(
        &self,
        event: &SessionEvent,
        position: EventPosition,
        workspace: Option<&Path>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let content = match &event.kind {
            SessionEventKind::Prompt {
                sender,
                text,
                images,
            } => self
                .prompt(&event.id, sender, text, images, workspace, cx)
                .into_any_element(),
            SessionEventKind::AssistantDelta { text } => {
                Self::markdown(&event.id, text, workspace, cx)
                    .when(!position.first, |el| el.mt(px(12.)))
                    .into_any_element()
            }
            SessionEventKind::ThoughtDelta { .. } | SessionEventKind::ToolCall { .. } => {
                unreachable!("思考与工具调用由过程组渲染")
            }
            SessionEventKind::Completed {
                summary,
                changed_files,
            } => v_flex()
                .when(!position.has_reply && !summary.trim().is_empty(), |el| {
                    el.mt_3()
                        .child(Self::markdown(&event.id, summary, workspace, cx))
                })
                .when(!changed_files.is_empty(), |el| {
                    el.child(h_flex().mt(px(14.)).gap(px(8.)).flex_wrap().children(
                        changed_files.iter().enumerate().map(|(index, path)| {
                            let full = SharedString::from(path.clone());
                            let context_path = full.clone();
                            let click_path = full.clone();
                            let click_workspace = workspace.map(PathBuf::from);
                            let menu_workspace = click_workspace.clone();
                            let name = Path::new(path)
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or(path);
                            h_flex()
                                .id(("changed-file", index))
                                .debug_selector(|| format!("changed-file:{index}"))
                                .gap_1p5()
                                .max_w_full()
                                .rounded(px(7.))
                                .px(px(9.))
                                .h(px(25.))
                                .bg(palette.soft_bg)
                                .cursor_pointer()
                                .hover(|el| {
                                    el.bg(palette.soft_bg.blend(palette.hover()))
                                        .text_color(palette.text_primary)
                                })
                                .text_color(palette.text_secondary)
                                .child(Icon::new(AppIcon::FileText).size(px(12.)))
                                .child(
                                    Label::new(name.to_owned())
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(11.))
                                        .font_family(cx.theme().mono_font_family.clone()),
                                )
                                .tooltip(move |window, cx| {
                                    Tooltip::new(full.clone()).build(window, cx)
                                })
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    if let Some(path) = super::markdown::changed_file_target(
                                        &click_path,
                                        click_workspace.as_deref(),
                                    ) {
                                        view.open_conversation_file(path, None, cx);
                                    } else {
                                        view.toast(ToastKind::Warning, "找不到此文件", cx);
                                    }
                                }))
                                .context_menu(move |menu, _, _| {
                                    let path = super::markdown::changed_file_target(
                                        &context_path,
                                        menu_workspace.as_deref(),
                                    );
                                    menu.item(
                                        PopupMenuItem::new("在 Finder 中显示")
                                            .disabled(path.is_none())
                                            .on_click(move |_, _, cx| {
                                                if let Some(path) = &path {
                                                    cx.reveal_path(path);
                                                }
                                            }),
                                    )
                                })
                        }),
                    ))
                })
                .into_any_element(),
            SessionEventKind::Failed { message } => Label::new(format!("执行失败：{message}"))
                .mt_3()
                .text_sm()
                .text_color(cx.theme().danger)
                .into_any_element(),
            SessionEventKind::Cancelled => Label::new("已停止")
                .mt_3()
                .text_sm()
                .text_color(palette.text_secondary)
                .into_any_element(),
        };
        div()
            .id(SharedString::from(event.id.clone()))
            .when(
                matches!(event.kind, SessionEventKind::Prompt { .. }),
                |el| {
                    el.when(!position.first, |el| el.mt_4())
                        .debug_selector(|| format!("turn-prompt:{}", event.id))
                },
            )
            .child(content)
    }

    fn prompt(
        &self,
        id: &str,
        sender: &str,
        text: &str,
        images: &[ImageAttachment],
        workspace: Option<&Path>,
        cx: &Context<Self>,
    ) -> Div {
        let palette = Palette::current(cx);
        let local = is_local_prompt_sender(sender);
        let has_text = !text.trim().is_empty();
        let content = v_flex()
            .min_w_0()
            .gap_2()
            .text_size(px(14.))
            .line_height(px(19.))
            .text_color(palette.text_body)
            .when(local, |el| {
                el.max_w(px(560.))
                    .rounded(px(14.))
                    .border_1()
                    .border_color(palette.control_border)
                    .bg(palette.soft_bg)
                    .px(px(13.))
                    .py(px(12.))
                    .when(has_text, |el| {
                        el.child(
                            div()
                                .debug_selector(|| "local-prompt-text".into())
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|view, _, window, cx| {
                                        view.timeline_focus.focus(window, cx);
                                    }),
                                )
                                .child(SelectableText::new("local-prompt-text", text.to_owned())),
                        )
                    })
            })
            .when(!local, |el| {
                let key = format!("prompt:{id}");
                let expanded = self.expanded_events.contains_key(&key);
                let excerpt = collapsed_prompt_excerpt(text);
                let plugin = sender.strip_prefix("plugin:");
                let source = match plugin {
                    Some(id) => format!("插件 {id}"),
                    None => self.bridge.display_name(sender).map_or_else(
                        || {
                            origin_label(&SessionOrigin::Brain {
                                brain_id: sender.to_owned(),
                            })
                        },
                        str::to_owned,
                    ),
                };
                el.w_full()
                    .relative()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(palette.hairline)
                    .bg(palette.soft_bg)
                    .pl_4()
                    .pr_3()
                    .py_3()
                    .mb_4()
                    .child(
                        div()
                            .absolute()
                            .left(px(1.))
                            .top(px(10.))
                            .bottom(px(10.))
                            .w(px(3.))
                            .rounded_full()
                            .bg(palette.brain_accent),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .min_h(px(24.))
                            .when(plugin.is_none(), |row| {
                                row.child(Self::brain_badge_icon(px(13.), cx))
                            })
                            .child(
                                Label::new(source)
                                    .text_size(px(12.))
                                    .font_medium()
                                    .min_w_0()
                                    .truncate(),
                            )
                            .child(
                                Label::new("指令")
                                    .text_size(px(11.))
                                    .text_color(palette.text_secondary)
                                    .flex_shrink_0(),
                            )
                            .children(excerpt.map(|_| {
                                Button::new("toggle-prompt")
                                    .debug_selector(|| key.clone())
                                    .ghost()
                                    .ml_auto()
                                    .h(px(24.))
                                    .px_2()
                                    .flex_shrink_0()
                                    .toggled(expanded)
                                    .text_size(px(12.))
                                    .text_color(palette.text_secondary)
                                    .label(if expanded { "收起" } else { "展开全部" })
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.toggle_event(&key, cx);
                                    }))
                            })),
                    )
                    .when(has_text, |el| {
                        if let Some(excerpt) = excerpt.filter(|_| !expanded) {
                            el.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .line_clamp(PROMPT_PREVIEW_LINES)
                                    .text_ellipsis()
                                    .child(format!("{excerpt}…")),
                            )
                        } else {
                            el.child(Self::markdown(id, text, workspace, cx))
                        }
                    })
            })
            .when(!images.is_empty(), |el| {
                el.child(
                    h_flex().flex_wrap().gap_2().children(
                        images
                            .iter()
                            .enumerate()
                            .map(|(index, image)| self.prompt_image(index, image, palette, cx)),
                    ),
                )
            });
        if local {
            h_flex().w_full().justify_end().mb(px(6.)).child(
                h_flex()
                    .id("local-prompt")
                    .group("local-prompt")
                    .items_end()
                    .min_w_0()
                    .when(has_text, |row| {
                        let text = text.to_owned();
                        row.child(
                            div()
                                .id("local-prompt-actions")
                                .flex_shrink_0()
                                .mr_1()
                                .invisible()
                                .group_hover("local-prompt", |style| style.visible())
                                .child(
                                    icon_button("copy-local-prompt", AppIcon::Copy, "复制消息")
                                        .size(px(22.))
                                        .text_color(palette.text_secondary)
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                text.clone(),
                                            ));
                                            view.toast(ToastKind::Success, "已复制消息", cx);
                                        })),
                                ),
                        )
                    })
                    .child(content),
            )
        } else {
            content
        }
    }

    fn attachment_thumbnail(
        &self,
        key: ThumbnailKey,
        fallback: Option<AnyElement>,
        cx: &Context<Self>,
    ) -> Div {
        let cache = self.thumbnails.clone();
        let view = cx.weak_entity();
        div()
            .relative()
            .when(
                fallback.is_none() || key.size == ThumbnailSize::Composer,
                |image| image.size_full().bg(Palette::current(cx).inset_bg),
            )
            .children(fallback)
            .child(
                canvas(
                    move |bounds, window, cx| {
                        if !window.content_mask().bounds.intersects(&bounds) {
                            return None;
                        }
                        let mut thumbnails = cache.borrow_mut();
                        if thumbnails.request(&key, Instant::now()) {
                            let renderer = cx.svg_renderer();
                            let source = key.clone();
                            let load = cx.background_executor().spawn(async move {
                                attachments::load_thumbnail(&source, renderer)
                            });
                            let key = key.clone();
                            let cache = cache.clone();
                            let view = view.clone();
                            window
                                .spawn(cx, async move |cx| {
                                    let image = load.await;
                                    let failed = image.is_none();
                                    let _ = cx.update(|window, cx| {
                                        let mut cache = cache.borrow_mut();
                                        for image in
                                            cache.insert(key.clone(), image, Instant::now())
                                        {
                                            image.drop_from_window(window);
                                        }
                                        if cache.is_visible(&key) {
                                            if let Some(view) = view.upgrade() {
                                                cx.notify(view.entity_id());
                                            }
                                        }
                                    });
                                    if failed {
                                        cx.background_executor()
                                            .timer(attachments::THUMBNAIL_RETRY)
                                            .await;
                                        let _ = cx.update(|_, cx| {
                                            if cache.borrow().is_visible(&key) {
                                                if let Some(view) = view.upgrade() {
                                                    cx.notify(view.entity_id());
                                                }
                                            }
                                        });
                                    }
                                })
                                .detach();
                        }
                        thumbnails.image(&key)
                    },
                    |bounds, image, window, cx| {
                        if let Some(image) = image {
                            let animated = image.animated()
                                && window.is_window_active()
                                && !cx.reduce_motion();
                            let (frame, index) = image.frame(animated);
                            let fitted = ObjectFit::Cover.get_bounds(bounds, frame.size(index));
                            let _ = window.paint_image(
                                bounds,
                                fitted,
                                Corners::all(px(8.)),
                                frame,
                                index,
                                false,
                            );
                            if animated {
                                window.request_animation_frame();
                            }
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
    }

    fn prompt_image(
        &self,
        index: usize,
        image: &ImageAttachment,
        palette: Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let path = image.path.clone();
        let name: SharedString = image
            .name
            .clone()
            .or_else(|| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "图片".into())
            .into();
        let key = ThumbnailKey {
            path: path.clone(),
            size: ThumbnailSize::Chat,
        };
        let failed = self.thumbnails.borrow().failed(&key);
        let fallback = failed.then(|| {
            h_flex()
                .max_w(px(190.))
                .gap_2()
                .px_2()
                .py_1()
                .rounded(px(6.))
                .bg(palette.inset_bg)
                .text_color(palette.text_secondary)
                .text_sm()
                .child(Icon::new(AppIcon::Image).size(px(14.)).flex_shrink_0())
                .child(div().min_w_0().truncate().child(name.clone()))
                .into_any_element()
        });
        let (width, height) = key.size.pixels();
        Button::new(("prompt-image", index))
            .ghost()
            .p_0()
            .when_else(
                failed,
                |button| button.h_auto(),
                |button| button.w(px(width as f32 / 2.)).h(px(height as f32 / 2.)),
            )
            .rounded(px(8.))
            .overflow_hidden()
            .accessibility_label(format!("打开图片 {name}"))
            .child(self.attachment_thumbnail(key, fallback, cx))
            .on_click(move |_, _, cx| {
                if path.is_file() {
                    cx.open_with_system(&path);
                }
            })
            .into_any_element()
    }

    fn process_group(
        &self,
        run: ProcessRun<'_>,
        live: bool,
        at_tail: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let key = format!("process-group:{}", run.events[0].id);
        let expanded = self.expanded_events.contains_key(&key);
        let total = run.events.len();
        let (icon, title, running) = process_group_header(&run, live, at_tail);
        let (status, status_color) = if running {
            ("执行中", palette.accent)
        } else {
            ("已完成", palette.status_ok)
        };
        let button =
            Button::new("toggle-process-group")
                .debug_selector(|| key.clone())
                .w_full()
                .h(px(27.))
                .px(px(3.))
                .rounded(px(4.))
                .toggled(expanded)
                .accessibility_label(format!("{title}，{status}"))
                .child(
                    h_flex()
                        .w_full()
                        .gap(px(7.))
                        .child(
                            Icon::new(if expanded {
                                AppIcon::ChevronDown
                            } else {
                                AppIcon::ChevronRight
                            })
                            .size(px(12.))
                            .flex_shrink_0()
                            .text_color(palette.text_secondary),
                        )
                        .child(Icon::new(icon).size(px(13.)).flex_shrink_0().text_color(
                            if running {
                                palette.accent
                            } else {
                                palette.text_secondary
                            },
                        ))
                        .child(
                            Label::new(title)
                                .text_size(px(12.5))
                                .min_w_0()
                                .flex_1()
                                .truncate(),
                        )
                        .child(
                            Label::new(status)
                                .text_size(px(11.))
                                .flex_shrink_0()
                                .text_color(status_color),
                        ),
                )
                .on_click(cx.listener({
                    let key = key.clone();
                    move |view, _, _, cx| view.toggle_event(&key, cx)
                }));
        let button = quiet_button(
            button,
            SharedString::from(format!("disclosure-hover/{key}")),
            (transparent_black(), palette.text_primary),
            window,
            cx,
        );
        v_flex()
            .id(SharedString::from(key))
            .child(button)
            .when(expanded, |el| {
                el.child(
                    v_flex()
                        .ml(px(20.))
                        .my_1()
                        .px_2()
                        .py_1()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(palette.hairline)
                        .bg(palette.soft_bg)
                        .children(run.events.iter().enumerate().map(|(index, event)| {
                            let last = index + 1 == total;
                            self.process_item(event, live, last && at_tail, !last, window, cx)
                        })),
                )
            })
    }

    fn process_item(
        &self,
        event: &SessionEvent,
        live: bool,
        at_tail: bool,
        border: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let disclosure = match &event.kind {
            SessionEventKind::ThoughtDelta { text } => Disclosure {
                icon: AppIcon::Sparkles,
                title: summary_line(text).unwrap_or("思考摘要"),
                tool_name: None,
                detail: text,
                status: (
                    if live && at_tail {
                        "归纳中"
                    } else {
                        "已归纳"
                    },
                    palette.text_secondary,
                ),
                border,
            },
            SessionEventKind::ToolCall {
                tool_name,
                summary,
                ok,
            } => Disclosure {
                icon: AppIcon::Wrench,
                title: summary_line(summary)
                    .filter(|line| line != tool_name)
                    .unwrap_or_default(),
                tool_name: Some(tool_name),
                detail: summary,
                status: match ok {
                    Some(true) => ("已完成", palette.status_ok),
                    Some(false) => ("失败", cx.theme().danger),
                    None if live => ("执行中", palette.accent),
                    None => ("已结束", palette.text_secondary),
                },
                border,
            },
            _ => unreachable!("过程条目仅包含思考或工具调用"),
        };
        div()
            .id(SharedString::from(event.id.clone()))
            .child(self.disclosure(&event.id, disclosure, window, cx))
    }

    fn toggle_event(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(session) = self.state.active() else {
            return;
        };
        if self.expanded_events.remove(id).is_none() {
            self.expanded_events
                .insert(id.to_owned(), session.session.id.clone());
        }
        cx.notify();
    }

    fn disclosure(
        &self,
        id: &str,
        disclosure: Disclosure<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = Palette::current(cx);
        let expanded = self.expanded_events.contains_key(id);
        let has_detail = !disclosure.detail.trim().is_empty();
        let progress = transition(
            SharedString::from(format!("disclosure/{id}")),
            if expanded { 1_f32 } else { 0. },
            Transition::new(Duration::from_millis(160)).ease(cubic_bezier(0.2, 0.8, 0.2, 1.)),
            window,
            cx,
        );
        let title: SharedString = disclosure.title.to_owned().into();
        let (status, status_color) = disclosure.status;
        let label = match disclosure.tool_name {
            Some(name) if !title.is_empty() => format!("{name}，{title}，{status}"),
            Some(name) => format!("{name}，{status}"),
            None => format!("{title}，{status}"),
        };
        let button = Button::new("disclosure")
            .debug_selector(|| format!("disclosure:{id}"))
            .w_full()
            .h(px(27.))
            .px(px(3.))
            .rounded(px(4.))
            .toggled(expanded)
            .disabled(!has_detail)
            .accessibility_label(label)
            .child(
                h_flex()
                    .w_full()
                    .gap(px(7.))
                    .child(
                        svg()
                            .path(AppIcon::ChevronRight.path())
                            .size(px(12.))
                            .flex_shrink_0()
                            .text_color(palette.text_secondary)
                            .opacity(if has_detail { 1. } else { 0. })
                            .with_transformation(Transformation::rotate(radians(
                                std::f32::consts::FRAC_PI_2 * progress,
                            ))),
                    )
                    .child(
                        Icon::new(disclosure.icon)
                            .size(px(13.))
                            .text_color(palette.text_secondary),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_1()
                            .gap(px(7.))
                            .text_size(px(12.5))
                            .children(disclosure.tool_name.map(|name| {
                                Label::new(name.to_owned())
                                    .min_w_0()
                                    .when(!title.is_empty(), |el| el.max_w(relative(0.5)))
                                    .truncate()
                                    .text_color(palette.tool_verb)
                            }))
                            .when(!title.is_empty(), |el| {
                                el.child(
                                    Label::new(title)
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .when(disclosure.tool_name.is_some(), |el| {
                                            el.text_color(palette.text_secondary)
                                        }),
                                )
                            }),
                    )
                    .child(
                        Label::new(status)
                            .text_size(px(11.))
                            .flex_shrink_0()
                            .text_color(status_color),
                    ),
            )
            .on_click(cx.listener({
                let id = id.to_owned();
                move |view, _, _, cx| view.toggle_event(&id, cx)
            }));
        let button = quiet_button(
            button,
            SharedString::from(format!("disclosure-hover/{id}")),
            (
                transparent_black(),
                palette
                    .text_primary
                    .blend(palette.text_secondary.opacity(0.20)),
            ),
            window,
            cx,
        );
        v_flex()
            .child(button)
            .when(expanded || progress > 0., |el| {
                el.child(MotionReveal::new(
                    "details-reveal",
                    progress,
                    Label::new(disclosure.detail.to_owned())
                        .w_full()
                        .pl(px(34.))
                        .pr_2()
                        .pt_1()
                        .pb_2()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(palette.text_secondary)
                        .opacity(progress)
                        .into_any_element(),
                ))
            })
            .when(disclosure.border, |el| {
                el.border_b_1().border_color(palette.hairline)
            })
    }
}

struct EventPosition {
    first: bool,
    has_reply: bool,
}

struct Disclosure<'a> {
    icon: AppIcon,
    title: &'a str,
    tool_name: Option<&'a str>,
    detail: &'a str,
    status: (&'static str, Hsla),
    border: bool,
}

struct ProcessRun<'a> {
    events: &'a [SessionEvent],
    thought_count: usize,
    latest_running: Option<(&'a str, &'a str)>,
}

fn process_run(events: &[SessionEvent]) -> Option<ProcessRun<'_>> {
    let request_id = events.first()?.request_id.as_ref();
    let mut len = 0;
    let mut thought_count = 0;
    let mut latest_running = None;
    for event in events {
        if len > 0 && (request_id.is_none() || event.request_id.as_ref() != request_id) {
            break;
        }
        match &event.kind {
            SessionEventKind::ThoughtDelta { .. } => thought_count += 1,
            SessionEventKind::ToolCall {
                tool_name,
                summary,
                ok,
            } => {
                if ok.is_none() {
                    latest_running = Some((tool_name.as_str(), summary.as_str()));
                }
            }
            _ => break,
        }
        len += 1;
    }
    (len > 0).then_some(ProcessRun {
        events: &events[..len],
        thought_count,
        latest_running,
    })
}

fn process_group_header(
    run: &ProcessRun<'_>,
    live: bool,
    at_tail: bool,
) -> (AppIcon, String, bool) {
    let step_title = |name: &str, summary: &str| {
        summary_line(summary)
            .filter(|line| *line != name)
            .map_or_else(|| name.to_owned(), |line| format!("{name} {line}"))
    };
    if live {
        if let Some((name, summary)) = run.latest_running {
            return (
                AppIcon::Wrench,
                format!("正在执行 · {}", step_title(name, summary)),
                true,
            );
        }
        if let Some(SessionEventKind::ThoughtDelta { text }) = run
            .events
            .last()
            .map(|event| &event.kind)
            .filter(|_| at_tail)
        {
            let title = summary_line(text)
                .map_or_else(|| "正在思考".into(), |line| format!("正在思考 · {line}"));
            return (AppIcon::Sparkles, title, true);
        }
    }
    let thought_count = run.thought_count;
    let tool_count = run.events.len() - thought_count;
    let (icon, title) = match run.events {
        [SessionEvent {
            kind: SessionEventKind::ToolCall {
                tool_name, summary, ..
            },
            ..
        }] => (AppIcon::Wrench, step_title(tool_name, summary)),
        _ if tool_count == 0 => (AppIcon::Sparkles, format!("已归纳 {thought_count} 段思考")),
        _ if thought_count == 0 => (AppIcon::Wrench, format!("已执行 {tool_count} 个步骤")),
        _ => (AppIcon::Wrench, format!("已思考并执行 {tool_count} 个步骤")),
    };
    (icon, title, false)
}

fn collapsed_prompt_excerpt(text: &str) -> Option<&str> {
    let text = text.trim_end();
    let char_limit = text
        .char_indices()
        .nth(PROMPT_PREVIEW_CHARS)
        .map_or(text.len(), |(index, _)| index);
    let excerpt = &text[..char_limit];
    let line_limit = excerpt
        .match_indices('\n')
        .nth(PROMPT_PREVIEW_LINES - 1)
        .map_or(excerpt.len(), |(index, _)| index);
    (line_limit < text.len()).then(|| excerpt[..line_limit].trim_end())
}

fn workspace_session_limit(limit: usize, selected_index: Option<usize>) -> usize {
    selected_index.map_or(limit, |index| {
        limit.max((index + 1).next_multiple_of(WORKSPACE_SESSION_PAGE))
    })
}

fn session_turn_starts(events: &[SessionEvent]) -> Vec<usize> {
    events
        .iter()
        .enumerate()
        .filter_map(|(index, event)| {
            (index == 0
                || (matches!(event.kind, SessionEventKind::Prompt { .. })
                    && (event.request_id.is_none()
                        || event.request_id != events[index - 1].request_id)))
                .then_some(index)
        })
        .collect()
}

fn follow_up_tooltip(mode: FollowUpMode, supports_steer: bool) -> &'static str {
    match (mode, supports_steer) {
        (FollowUpMode::Steer, true) => "插话（实时纠正）",
        (FollowUpMode::Steer, false) => "插话（打断续聊）",
        (FollowUpMode::Queue, _) => "排队（本轮完成后发送）",
    }
}

fn recent_session_events<'a>(
    events: &'a [SessionEvent],
    starts: &[usize],
    visible_turns: usize,
) -> (&'a [SessionEvent], usize) {
    let earlier_turns = starts.len().saturating_sub(visible_turns);
    let start = starts.get(earlier_turns).copied().unwrap_or(events.len());
    (&events[start..], earlier_turns)
}

fn summary_line(text: &str) -> Option<&str> {
    text.lines()
        .map(|line| line.trim().trim_matches(['#', '*', '_', '`', ' ']))
        .find(|line| !line.is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionIndicator {
    WaitingQuestion,
    WaitingApproval,
    Running,
    Failed,
    CompletedUnread,
}

impl SessionIndicator {
    fn priority(self) -> u8 {
        match self {
            Self::WaitingQuestion => 0,
            Self::WaitingApproval => 1,
            Self::Running => 2,
            Self::Failed => 3,
            Self::CompletedUnread => 4,
        }
    }

    fn workspace_activity(self, palette: Palette) -> (&'static str, Hsla) {
        match self {
            Self::WaitingQuestion => ("有会话待回答", palette.status_warning),
            Self::WaitingApproval => ("有会话待确认", palette.status_warning),
            Self::Running => ("有会话运行中", palette.status_ok),
            Self::Failed => ("有会话执行错误", palette.status_error),
            Self::CompletedUnread => ("有已完成未读会话", palette.md_link),
        }
    }
}

fn session_indicator(
    session: &Session,
    pending_question: bool,
    pending_approval: bool,
) -> Option<SessionIndicator> {
    if pending_question {
        Some(SessionIndicator::WaitingQuestion)
    } else if pending_approval {
        Some(SessionIndicator::WaitingApproval)
    } else if session.status == SessionStatus::Running {
        Some(SessionIndicator::Running)
    } else if session.status == SessionStatus::Failed {
        Some(SessionIndicator::Failed)
    } else if session.status == SessionStatus::Completed && session.unread {
        Some(SessionIndicator::CompletedUnread)
    } else {
        None
    }
}

fn workspace_activity_indicator(
    sessions: &[&Session],
    pending_questions: &HashSet<&str>,
    pending_approvals: &HashSet<&str>,
    palette: Palette,
) -> Option<(&'static str, Hsla)> {
    sessions
        .iter()
        .filter_map(|session| {
            session_indicator(
                session,
                pending_questions.contains(session.id.as_str()),
                pending_approvals.contains(session.id.as_str()),
            )
        })
        .min_by_key(|indicator| indicator.priority())
        .map(|indicator| indicator.workspace_activity(palette))
}
