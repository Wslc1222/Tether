mod approval;
pub(super) mod minimap;
pub(super) mod question;

#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use gpui_kit::{
    base::{
        h_flex,
        input::Paste,
        motion::{transition, Transition},
        v_flex, StyledExt,
    },
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::{Enter, Escape, IndentInline, InputEvent, MoveDown, MoveUp, TextareaState},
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
    FollowUpMode, FollowUpOutcome, QueuedPrompt, RunnerInfo, Session, SessionEvent,
    SessionEventKind, SessionOrigin, SessionStatus, TitleGenerationRequest,
};

use crate::{
    attachments::{self, AttachmentSource, ThumbnailKey, ThumbnailSize, MAX_IMAGES},
    icons::AppIcon,
    state::origin_label,
    terminal,
};

use super::{
    chat::{
        composer,
        message::{attachment_thumbnail, badge, sender_header, thinking_indicator, Message},
        minimap::{ChatMinimapEntry, Jump},
        process::{self, process_run},
        timeline::{
            timeline_content, ChatViewport, ReadingColumn, Timeline, TimelineItem, TimelineMeasure,
        },
    },
    icon_button,
    motion::{quiet_button, running_dot, HOVER},
    new_session::missing_composer_requirement,
    palette::{tabular_numbers, Palette, RADIUS_CARD, RADIUS_CONTROL},
    reading_position::ReadingAnchor,
    slash_composer::SlashAction,
    status_dot,
    tab_strip::{Tab, TabAction, TabStrip},
    toast::ToastKind,
    TetherWindow, View, CHROME_TOP, SIDEBAR_WIDTH,
};

const WORKSPACE_SESSION_PAGE: usize = 5;
const SESSION_TURN_PAGE: usize = 5;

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
            .rounded(RADIUS_CARD)
            .bg(palette.surface_bg)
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
        self.collapsed_sidebars.remove(&self.view);
        self.expand_session_workspace(&workspace_id);
        if self.view == View::BotWeb {
            self.web_sessions_collapsed = false;
            self.show_sessions_in_sidebar = true;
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
            let indent = if group.is_some() { 12. } else { 0. };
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
                            .pl(px(indent + 14.))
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
                            .pl(px(indent + 18.))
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
                                            .font_features(tabular_numbers())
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
            .w_full()
            .h_full()
            .flex_shrink_0()
            .child(
                h_flex()
                    .h(px(CHROME_TOP))
                    .flex_shrink_0()
                    .justify_end()
                    .pr_2()
                    .child(
                        h_flex()
                            .gap(px(2.))
                            .child(
                                icon_button(
                                    "locate-active-session",
                                    AppIcon::LocateFixed,
                                    "定位当前会话",
                                )
                                .size(px(24.))
                                .text_color(palette.text_secondary)
                                .debug_selector(|| "locate-active-session".into())
                                .disabled(selected_id.is_none())
                                .on_click(cx.listener(
                                    |view, _, _, cx| {
                                        view.locate_active_session(cx);
                                    },
                                )),
                            )
                            .child(
                                icon_button(
                                    "new-workspace-group",
                                    AppIcon::Folders,
                                    "新建工作区分组",
                                )
                                .ml_1()
                                .size(px(24.))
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
                                    .size(px(24.))
                                    .text_color(palette.text_secondary)
                                    .disabled(self.runtime.is_none())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.choose_workspace_directory(window, cx)
                                    })),
                            )
                            .child(
                                icon_button("new-session", AppIcon::Plus, "新建会话")
                                    .debug_selector(|| "new-session".into())
                                    .ml_1()
                                    .primary()
                                    .disabled(
                                        self.state.workspaces.is_empty() || self.runtime.is_none(),
                                    )
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.begin_session(window, cx)
                                    })),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .h(px(36.))
                    .justify_between()
                    .pl_3()
                    .pr_2()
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
                            .child(Label::new("工作区").text_size(px(13.)).font_semibold()),
                    )
                    .child(self.session_sort_control(cx)),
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
                    .small()
                    .h(px(24.))
                    .px_1()
                    .label(current.label())
                    .child(Icon::new(AppIcon::ChevronDown).size(px(12.)))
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
        let (hovered, background) = window.with_element_namespace(row_id.clone(), |window| {
            let hovered = window.use_keyed_state("hovered", cx, |_, _| false);
            let highlighted = *hovered.read(cx) || menu_open;
            let target = match (selected, highlighted) {
                (true, true) => palette.selected_bg().blend(palette.hover()),
                (true, false) => palette.selected_bg(),
                (false, true) => palette.hover(),
                (false, false) => transparent_black(),
            };
            let background = transition("background", target, Transition::new(HOVER), window, cx);
            (hovered, background)
        });
        let shown_title: SharedString = session.title.replace(['\r', '\n'], " ").into();
        let title = div()
            .debug_selector(|| format!("session-title:{id}"))
            .flex_1()
            .min_w_0()
            .h(px(17.))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(12.5))
            .line_height(px(17.))
            .when(selected, |el| el.font_medium().text_color(palette.accent))
            .child(Label::new(shown_title).w_full().truncate());
        let indicator = session_indicator(session, pending_question, pending_approval);
        let show_actions = *hovered.read(cx) || menu_open;
        let show_bot = show_actions && Self::has_bot_source(session);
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
            .rounded(RADIUS_CONTROL)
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
                        .when(show_bot, |tail| {
                            tail.child(
                                h_flex()
                                    .id("bot-badge")
                                    .debug_selector(|| format!("session-bot-badge:{id}"))
                                    .child(Self::bot_badge_icon(px(13.), cx))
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
                    .rounded(RADIUS_CONTROL)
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

    fn generate_session_title(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        if !self.generating_titles.insert(id.to_owned()) {
            return;
        }
        self.toast(ToastKind::Info, "正在生成标题…", cx);
        let session_id = id.to_owned();
        let generation = cx.background_spawn(async move {
            let result = runtime.generate_session_title(TitleGenerationRequest {
                session_id: Some(session_id.clone()),
                apply: true,
                ..Default::default()
            })?;
            if !result.applied && runtime.get_session(&session_id)?.is_none() {
                return Err(tether_core::RuntimeError::SessionNotFound(session_id));
            }
            Ok(result)
        });
        let id = id.to_owned();
        cx.spawn(async move |view, cx| {
            let result = generation.await;
            let _ = view.update(cx, |view, cx| {
                view.generating_titles.remove(&id);
                match result {
                    Ok(result) if result.applied => view.toast(
                        ToastKind::Success,
                        format!("已更新标题：{}", result.title),
                        cx,
                    ),
                    Ok(_) => {
                        view.toast(ToastKind::Info, "标题已在生成期间更新，已保留当前标题", cx)
                    }
                    Err(tether_core::RuntimeError::SessionNotFound(_)) => {
                        view.toast(ToastKind::Warning, "会话已删除，未更新标题", cx)
                    }
                    Err(tether_core::RuntimeError::EmptyPrompt) => {
                        view.toast(ToastKind::Warning, "会话还没有可用于生成标题的消息", cx)
                    }
                    Err(error) => {
                        view.toast(ToastKind::Warning, format!("无法更新标题：{error}"), cx)
                    }
                }
            });
        })
        .detach();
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
        let delete_title = format!("删除会话「{}」？", session.title);
        let disabled = self.runtime.is_none() || session.status == SessionStatus::Running;
        let generating = self.generating_titles.contains(&session.id);
        let generation_disabled = self.runtime.is_none() || generating;
        let entries = self.plugin_menu_entries(false);
        let menu_key = SharedString::from(format!(
            "session-menu:{id}:{disabled}:{generating}:{generation_disabled}:{runner_id}:{external_id:?}:{entries:?}"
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
                        let generate = PopupMenuItem::new(if generating {
                            "正在生成标题…"
                        } else {
                            "生成标题"
                        })
                        .icon(Icon::new(AppIcon::Sparkles))
                        .disabled(generation_disabled)
                        .on_click({
                            let (view, id) = (view.clone(), id.clone());
                            move |_, _, cx| {
                                let _ = view
                                    .update(cx, |view, cx| view.generate_session_title(&id, cx));
                            }
                        });
                        let delete = PopupMenuItem::new("删除会话")
                            .icon(Icon::new(AppIcon::Trash2))
                            .disabled(disabled)
                            .danger()
                            .on_click({
                                let (view, id, title) =
                                    (view.clone(), id.clone(), delete_title.clone());
                                move |_, window, cx| {
                                    let _ = view.update(cx, |view, cx| {
                                        view.confirm_removal(
                                            super::workspace::Removal::Session(id.to_string()),
                                            &title,
                                            window,
                                            cx,
                                        );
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
                            menu.item(generate).item(delete)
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

    pub(super) fn bot_badge_icon(size: Pixels, cx: &App) -> AnyElement {
        Icon::new(AppIcon::Bot)
            .size(size)
            .flex_shrink_0()
            .text_color(Palette::current(cx).bot_accent)
            .into_any_element()
    }

    pub(super) fn has_bot_source(session: &Session) -> bool {
        session.has_bot_prompt || matches!(session.origin, SessionOrigin::Bot { .. })
    }

    fn session_badge_label(&self, session: &Session) -> String {
        let runner_name = self.state.runner_display_name(&session.runner_id);
        if Self::has_bot_source(session) {
            let source = match &session.origin {
                origin @ SessionOrigin::Bot { .. } => origin_label(origin),
                SessionOrigin::Local => "Bot 指令".into(),
            };
            format!("{source} → {runner_name}")
        } else {
            runner_name.to_owned()
        }
    }

    pub(super) fn session_metadata(&self, session: &Session, cx: &App) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let label = self.session_badge_label(session);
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
            .rounded(RADIUS_CONTROL)
            .bg(palette.soft_bg)
            .child(Self::bot_badge_icon(px(13.5), cx))
            .child(
                div()
                    .debug_selector(|| "session-source-arrow".into())
                    .flex_shrink_0()
                    .child(
                        Icon::new(AppIcon::ArrowRight)
                            .size(px(11.))
                            .text_color(palette.text_secondary),
                    ),
            )
            .child(self.runner_icon(&session.runner_id, px(13.5), cx))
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
                        .placeholder("继续对话，或输入 / 查看命令")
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

    fn discard_new_session_draft(&mut self, id: &str) {
        self.drafts.remove(id);
        self.draft_images.remove(id);
    }

    pub(super) fn prune_workspace_drafts(&mut self) {
        let workspaces = &self.state.workspaces;
        let removed = |id: &str| !workspaces.iter().any(|workspace| workspace.id == id);
        let discarded: Vec<_> = self
            .parked_drafts
            .extract_if(|id, _| removed(id))
            .map(|(_, draft)| draft)
            .chain(
                self.session_draft
                    .take_if(|draft| removed(&draft.workspace_id)),
            )
            .collect();
        for draft in discarded {
            self.discard_new_session_draft(&draft.id);
        }
    }

    pub(super) fn activate_command_tab(
        &mut self,
        id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = self.plugins.active_command_tab.as_deref() != id;
        if let Some(id) = id {
            if matches!(self.view, View::Plugin(_)) {
                if let Some(tab) = self
                    .plugins
                    .command_tabs
                    .iter_mut()
                    .find(|tab| tab.plugin_id == id)
                {
                    tab.return_view = Some(self.view.clone());
                }
            }
            self.plugins.active_command_tab = Some(id.into());
            self.select_webview_slot(id, tether_plugins::PluginSlot::CommandTab, cx);
            // set_view 同步原生页面前，目标标签必须已经可见。
            if self.view != View::Command {
                self.set_view(View::Command, window, cx);
            } else {
                // 临时让位给活动标签，保留普通会话的自动停靠偏好。
                self.close_plugin_popover(cx);
            }
        } else {
            self.plugins.select_session_tab();
        }
        if changed {
            if let Some(id) = id {
                // 同一共享编辑器跨槽移动时仍由原焦点接收键盘输入。
                if !self.plugins.shared_editor_focused(id, window, cx) {
                    window.blur(cx);
                }
            } else if self.view == View::Command {
                self.open_unread_session(cx);
                self.focus_composer(window, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn close_command_tab(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let destination = self.take_tab_return_view(id);
        self.plugins.right.tab_entries.remove(id);
        self.plugins.command_tabs.retain(|tab| tab.plugin_id != id);
        if let Some(destination) = destination {
            self.plugins.active_command_tab = None;
            self.set_view(destination, window, cx);
        } else if self.plugins.active_command_tab.as_deref() == Some(id) {
            self.activate_command_tab(None, window, cx);
        }
        cx.notify();
    }

    pub(super) fn session_tab(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::current(cx);
        let tab = if let Some(row) = self.state.active() {
            let session = &row.session;
            let workspace = self
                .state
                .workspaces
                .iter()
                .find(|w| w.id == session.workspace_id)
                .map_or("工作区已移除", |w| w.name.as_str());
            let source = if Self::has_bot_source(session) {
                self.session_badge_label(session)
            } else {
                format!(
                    "本地 · {}",
                    self.state.runner_display_name(&session.runner_id)
                )
            };
            let (status, dot) = match session_indicator(
                session,
                row.pending_question.is_some(),
                row.pending_approval.is_some(),
            ) {
                Some(SessionIndicator::WaitingQuestion) => {
                    (" · 待回答", Some((palette.status_warning, false)))
                }
                Some(SessionIndicator::WaitingApproval) => {
                    (" · 待审批", Some((palette.status_warning, false)))
                }
                Some(SessionIndicator::Running) => (" · 运行中", Some((palette.tool_verb, true))),
                _ => ("", None),
            };
            Tab {
                id: &session.id,
                label: &session.title,
                tooltip: format!("{} · {workspace} · {source}{status}", session.title),
                icon: None,
                dot,
                badge: None,
                close: None,
            }
        } else if let Some((draft, workspace)) =
            self.session_draft.as_ref().zip(self.draft_workspace())
        {
            Tab {
                id: &draft.id,
                label: "新会话",
                tooltip: format!("新会话 · {}", workspace.name),
                icon: None,
                dot: None,
                badge: None,
                close: Some((AppIcon::Close, "取消新会话")),
            }
        } else {
            Tab {
                id: "session:empty",
                label: self.view.title(),
                tooltip: self.view.title().into(),
                icon: None,
                dot: None,
                badge: None,
                close: None,
            }
        };
        let active_id = self.plugins.active_command_tab.as_deref().unwrap_or(tab.id);
        let mut items = vec![tab];
        items.extend(self.plugins.command_tabs.iter().map(|item| Tab {
            id: &item.plugin_id,
            label: &item.title,
            tooltip: item.title.clone(),
            icon: Some(item.icon.unwrap_or(AppIcon::Blocks)),
            dot: None,
            badge: item.badge.as_deref().map(|text| {
                (
                    text,
                    super::plugin::tone_color(item.badge_tone.as_deref(), cx)
                        .unwrap_or(palette.status_error),
                )
            }),
            close: Some((AppIcon::Close, "关闭标签页")),
        }));
        TabStrip {
            active_id: Some(active_id),
            items,
            add_tooltip: Some("新建会话"),
            grow: true,
            max_width: 210.,
            reorder_from: Some(1),
        }
        .render(
            "session-tabs".into(),
            window,
            cx,
            |view, event, window, cx| {
                let id = match event {
                    TabAction::Reorder { from, to } => {
                        super::tab_strip::reorder(
                            &mut view.plugins.command_tabs,
                            from,
                            to,
                            |tab| &tab.plugin_id,
                        );
                        cx.notify();
                        return;
                    }
                    TabAction::Add => {
                        view.begin_session(window, cx);
                        return;
                    }
                    TabAction::Select(id) => {
                        let plugin = view
                            .plugins
                            .command_tabs
                            .iter()
                            .any(|tab| tab.plugin_id == id);
                        view.activate_command_tab(plugin.then_some(id), window, cx);
                        return;
                    }
                    TabAction::Close(id)
                        if view
                            .plugins
                            .command_tabs
                            .iter()
                            .any(|tab| tab.plugin_id == id) =>
                    {
                        view.close_command_tab(id, window, cx);
                        return;
                    }
                    TabAction::Close(id) => id,
                    _ => return,
                };
                if view.session_draft.take_if(|draft| draft.id == id).is_none() {
                    return;
                }
                view.discard_new_session_draft(id);
                let previous = view
                    .draft_return_session
                    .take()
                    .filter(|id| view.state.sessions.iter().any(|row| row.session.id == *id))
                    .or_else(|| {
                        view.state
                            .sessions
                            .first()
                            .map(|row| row.session.id.clone())
                    });
                if let Some(id) = previous {
                    view.select_session(&id, window, cx);
                } else {
                    view.set_view(View::Command, window, cx);
                }
            },
        )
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
        self.draft_return_session = None;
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
        self.plugins.select_session_tab();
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
        let backdrop = self.plugins.active_command_tab.is_some();
        if !backdrop {
            self.prepare_question_draft(window, cx);
            self.refresh_slash_composer(window, cx);
        }
        let viewport = self.state.active().map(|row| {
            let id = &row.session.id;
            self.session_viewports
                .entry(id.clone())
                .or_insert_with(|| {
                    ChatViewport::new(
                        self.session_reading_anchors
                            .get(id)
                            .cloned()
                            .unwrap_or(ReadingAnchor::Latest),
                    )
                })
                .clone()
        });
        let Some(id) = self
            .composer_id()
            .or_else(|| self.state.active().map(|row| row.session.id.as_str()))
            .filter(|id| self.runtime.is_some() && self.drafts.contains_key(*id))
        else {
            return self.empty_console(cx);
        };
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
        let (visible_turns, target_turn, tail_padding) =
            viewport
                .as_ref()
                .map_or((visible_turns, None, px(0.)), |viewport| {
                    viewport.prepare(
                        starts
                            .iter()
                            .map(|&start| Some(all_events[start].id.as_str())),
                        visible_turns,
                        true,
                    )
                });
        let (events, earlier_turns) = recent_session_events(all_events, starts, visible_turns);
        let mut turn_starts = starts[earlier_turns..].iter().copied().peekable();
        let first_event = all_events.len() - events.len();
        let mut turn_children = Vec::new();
        let track_rows = viewport.as_ref().is_some_and(ChatViewport::tracking_rows);
        let mut reading_rows = Vec::new();
        let mut has_reply = false;
        let latest_request = events.last().and_then(|event| event.request_id.as_deref());
        let mut items = Vec::new();
        let message_menu = std::rc::Rc::new(self.plugin_menu_entries(true));
        let expanded = |key: &str| self.expanded_events.contains_key(key);
        let view = cx.weak_entity();
        let source = super::markdown::FileSource::Session(SharedString::from(id.to_owned()));
        let disclosures = process::DisclosureState {
            view: super::chat::blocks::BlockView {
                workspace,
                file_source: &source,
                compact: false,
                user: false,
                thumbnails: &self.thumbnails,
                cache: &self.inline_diffs,
            },
            scope: "",
            expanded: &expanded,
            toggle: std::rc::Rc::new(move |key, cx| {
                let _ = view.update(cx, |view, cx| view.toggle_event(key, cx));
            }),
        };
        let column = ReadingColumn::new(
            SharedString::from(format!("timeline:{id}")).into(),
            window,
            cx,
        );
        let model = model
            .or_else(|| runner.and_then(|r| r.default_model.as_deref()))
            .map(|model| runner.map_or(model, |r| r.model_display_name(model)));
        let effort =
            thinking_level.or_else(|| runner.and_then(|r| r.default_thinking_level.as_deref()));
        let details = model
            .into_iter()
            .chain(effort)
            .collect::<Vec<_>>()
            .join(" · ");
        let mut bot_source = session.and_then(|session| match &session.origin {
            SessionOrigin::Bot { bot_id } => {
                Some(self.bridge.display_name(bot_id).unwrap_or(bot_id))
            }
            _ => None,
        });
        let mut last_visible_request: Option<Option<&str>> = None;
        let mut remaining = events;
        while let Some((event, rest)) = remaining.split_first() {
            let index = events.len() - remaining.len();
            if turn_starts.next_if_eq(&(first_event + index)).is_some() {
                // 连续的思考与工具调用可能合并成一个时间线条目。
                turn_children.push(TimelineItem {
                    id: event.id.clone(),
                    index: earlier_turns + turn_children.len(),
                    child: items.len() + usize::from(earlier_turns > 0),
                });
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
            if let SessionEventKind::Prompt { sender, .. } = &event.kind {
                bot_source = self.bridge.display_name(sender);
            }
            let live = running && event.request_id.as_deref() == latest_request;
            let continuation = last_visible_request == Some(event.request_id.as_deref())
                && !matches!(
                    event.kind,
                    SessionEventKind::Prompt { .. }
                        | SessionEventKind::Failed { .. }
                        | SessionEventKind::Cancelled
                );
            let mut message =
                Message::new(&event.id, tether_plugins::ui::ChatMessageRole::Assistant);
            message.workspace = workspace;
            message.outside_avatar = column.outside_avatar;
            if let SessionEventKind::Plan { entries } = &event.kind {
                remaining = rest;
                if entries.is_empty() {
                    continue;
                }
                message.blocks.push(
                    div()
                        .id(SharedString::from(format!("plan/{}", event.id)))
                        .child(super::chat::blocks::plan(entries, palette))
                        .into_any_element(),
                );
            } else if let Some(run) = process_run(remaining) {
                remaining = &remaining[run.events.len()..];
                message.processes.push(
                    process::render_events(
                        run,
                        live,
                        remaining.is_empty(),
                        &disclosures,
                        window,
                        cx,
                    )
                    .into_any_element(),
                );
            } else {
                remaining = rest;
            }
            let empty_completion = matches!(&event.kind, SessionEventKind::Completed { summary, changed_files }
                if (has_reply || summary.trim().is_empty()) && changed_files.is_empty());
            if !empty_completion {
                last_visible_request = if matches!(
                    event.kind,
                    SessionEventKind::Prompt { .. }
                        | SessionEventKind::Failed { .. }
                        | SessionEventKind::Cancelled
                ) {
                    None
                } else {
                    Some(event.request_id.as_deref())
                };
            }
            let item = if empty_completion {
                div().id(SharedString::from(event.id.clone()))
            } else {
                if let Some(session) = session.filter(|_| {
                    !continuation && !matches!(event.kind, SessionEventKind::Prompt { .. })
                }) {
                    let name = runner.map_or(session.runner_id.as_str(), |r| &r.display_name);
                    message.avatar = Some(self.runner_icon(
                        &session.runner_id,
                        px(if column.outside_avatar { 20. } else { 14. }),
                        cx,
                    ));
                    message.header = Some(
                        sender_header(
                            name,
                            None,
                            (!details.is_empty()).then_some(details.as_str()),
                            &[],
                            cx,
                        )
                        .when_some(bot_source, |header, bot| {
                            header.child(badge("reply-source", bot, palette.bot_accent, false))
                        })
                        .into_any_element(),
                    );
                }
                self.chat_event(event, message, has_reply, cx)
                    .when(index > 0, |row| {
                        row.mt(px(if continuation { 6. } else { 18. }))
                    })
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
            // 阅读锚点细化到实际消息行，缩略图和持久化仍以轮次为单位。
            if track_rows {
                reading_rows.push((
                    event.id.clone(),
                    items.len() + usize::from(earlier_turns > 0),
                ));
            }
            if message_menu.is_empty() || empty_completion {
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
                let item = item.relative().group("plugin-message").child(
                    h_flex()
                        .absolute()
                        .bottom_0()
                        .right_0()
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
            send.size(px(30.)).rounded_full(),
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
            AppIcon::Paperclip,
            if supports_images {
                "添加图片"
            } else {
                "当前执行器不支持图片"
            },
        )
        .size(px(24.))
        .text_color(palette.text_secondary)
        .debug_selector(|| "attach-images".into())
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
                        .rounded(RADIUS_CONTROL)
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
                            attachment_thumbnail(&self.thumbnails, key, fallback, cx)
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
        let header = (earlier_turns > 0)
            .then(|| {
                let session_id = id.to_owned();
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
                    }))
                    .into_any_element()
            })
            .into_iter()
            .collect();
        let footer = show_thinking
            .then(|| {
                thinking_indicator("正在思考…", palette.text_secondary, cx)
                    .debug_selector(|| "timeline-thinking".into())
                    .mt_3()
                    .into_any_element()
            })
            .into_iter()
            .chain(row.and_then(|row| row.save_error.as_ref()).map(|error| {
                Label::new(format!("保存结果失败：{error}"))
                    .mt_3()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .into_any_element()
            }))
            .collect();
        let viewport = viewport.unwrap_or_else(|| ChatViewport::new(ReadingAnchor::Latest));
        let content = timeline_content(header, items, footer, None, px(0.), tail_padding);
        let content = viewport.measure(
            content,
            TimelineMeasure {
                items: turn_children,
                reading_rows,
                target: target_turn,
                on_anchor: Some(std::rc::Rc::new({
                    let id = id.to_owned();
                    let view = cx.weak_entity();
                    move |anchor, viewport, cx| {
                        let _ = view.update(cx, |view, cx| {
                            if view.composer_id() == Some(id.as_str())
                                && view
                                    .session_viewports
                                    .get(&id)
                                    .is_some_and(|current| current.same_viewport(viewport))
                                && view.state.active().is_some_and(|row| !row.session.unread)
                            {
                                view.record_session_reading_anchor(&id, anchor, cx);
                            }
                        });
                    }
                })),
            },
            cx,
        );
        let rail = show_minimap.then(|| {
            let turns = minimap_items
                .iter()
                .zip(starts)
                .map(|(item, &start)| ChatMinimapEntry {
                    id: &all_events[start].id,
                    preview: &item.preview,
                    source: Some(if item.from_bot { "Bot 指令" } else { "你" }),
                    accent: item.from_bot,
                    loaded: item.index >= earlier_turns,
                    can_load: true,
                    substantial: item.substantial,
                });
            let session_id = id.to_owned();
            let view = cx.weak_entity();
            let jump: Jump = std::rc::Rc::new(move |index, turn_id, loaded, cx| {
                let _ = view.update(cx, |view, cx| {
                    if view.composer_id() != Some(session_id.as_str()) {
                        return;
                    }
                    let Some(viewport) = view.session_viewports.get(&session_id) else {
                        return;
                    };
                    if !loaded {
                        let limit = view
                            .session_turn_limits
                            .entry(session_id.clone())
                            .or_default();
                        *limit = (*limit).max(total_turns - index);
                    }
                    let anchor = viewport.jump(index, turn_id, index + 1 == total_turns);
                    view.record_session_reading_anchor(&session_id, anchor, cx);
                    cx.notify();
                });
            });
            viewport.rail(id, turns, jump, column.rail_inset, window, cx)
        });
        let timeline = Timeline {
            id: format!("timeline:{id}").into(),
            selector: "timeline",
            column,
            viewport,
            focus: self.timeline_focus.clone(),
            content,
            rail,
            sync_embeds: !backdrop,
        }
        .render(cx);
        let view = cx.entity().downgrade();
        let toast = (self.plugin_webview_target().is_none()
            && !self.open_overlays.contains("plugin-modal")
            && !self.open_overlays.contains("plugin-right-panel"))
        .then(|| self.toast_element(false, window, cx))
        .flatten();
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
            .child(timeline)
            .child(
                composer::Dock {
                    question: row
                        .and_then(|row| row.pending_question.as_ref())
                        .map(|question| self.question_card(question, palette, cx)),
                    switcher: None,
                    queue: row
                        .filter(|row| !row.queued.is_empty())
                        .map(|row| Self::queued_prompts(id, &row.queued, running, palette, cx)),
                    approval: row
                        .and_then(|row| row.pending_approval.as_ref())
                        .map(|approval| self.approval_card(approval, palette, cx)),
                    frame: div()
                        .relative()
                        .w_full()
                        .flex_shrink_0()
                        .child(
                            composer::frame(
                                SharedString::from(format!("composer-border:{id}")),
                                focused,
                                None,
                                palette,
                                window,
                                cx,
                            )
                            .pb(px(9.))
                            .capture_action(cx.listener(|view, action: &Enter, window, cx| {
                                if !action.secondary && !action.shift {
                                    view.slash_action(SlashAction::Accept, window, cx);
                                }
                            }))
                            .capture_action(cx.listener(|view, _: &IndentInline, window, cx| {
                                view.slash_action(SlashAction::Accept, window, cx);
                            }))
                            .capture_action(cx.listener(|view, _: &MoveUp, window, cx| {
                                view.slash_action(SlashAction::MoveUp, window, cx);
                            }))
                            .capture_action(cx.listener(|view, _: &MoveDown, window, cx| {
                                view.slash_action(SlashAction::MoveDown, window, cx);
                            }))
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
                                // Textarea 自带内边距，文字左缘与下方工具对齐。
                                composer::editor_field()
                                    .px(px(6.))
                                    .pt(px(6.))
                                    .pb(px(8.))
                                    .min_h(px(59.))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|view, _, window, cx| {
                                            view.focus_composer(window, cx);
                                        }),
                                    )
                                    .child(composer::editor(input)),
                            )
                            .child(
                                composer::toolbar(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(8.))
                                        .child(attach.flex_shrink_0())
                                        .child(
                                            div()
                                                .w(px(1.))
                                                .h(px(14.))
                                                .flex_shrink_0()
                                                .bg(palette.hairline),
                                        )
                                        .child(
                                            self.composer_options(id, session, runner, window, cx),
                                        )
                                        .child(self.composer_permission(id, session, cx))
                                        .children(
                                            session
                                                .is_none()
                                                .then(|| self.composer_workspace(id, cx))
                                                .flatten(),
                                        ),
                                    h_flex()
                                        .flex_shrink_0()
                                        .gap_1()
                                        .children(extra_actions.into_iter().flatten())
                                        .child(
                                            send.flex_shrink_0()
                                                .debug_selector(|| "composer-action".into()),
                                        ),
                                )
                                .px(px(14.)),
                            ),
                        )
                        .children(self.slash_popup(window, cx)),
                    footer: self
                        .composer_footer(window, cx)
                        .map(IntoElement::into_any_element),
                }
                .render(
                    SharedString::from(format!("composer-dock:{id}")),
                    window,
                    cx,
                )
                .pb(px(13.))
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
        let resume = (!running).then(|| {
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
        });
        let rows = queued.iter().enumerate().map(|(index, prompt)| {
            let summary = prompt
                .text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty());
            let session_id = session_id.clone();
            let queued_id = SharedString::from(prompt.id.clone());
            let remove = composer::remove_queued_button(
                &queued_id,
                index,
                format!("移除第 {} 条待发消息", index + 1),
            )
            .on_click(cx.listener(move |view, _, _, cx| {
                if let Some(reclaim) = view.runtime.as_ref().and_then(|runtime| {
                    runtime.remove_queued_prompt_deferred(&session_id, &queued_id)
                }) {
                    cx.background_spawn(async move { reclaim() }).detach();
                }
            }));
            composer::QueueRow {
                id: &prompt.id,
                target: None,
                preview: summary.unwrap_or("图片消息"),
                image_count: prompt.images.len() as u32,
                paused_hint: None,
                resume: None,
                remove,
            }
            .render(palette)
        });
        composer::queue_bar("待发队列", resume, rows, palette)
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
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        let save =
            cx.background_spawn(
                async move { attachments::save_images(&runtime, sources, remaining) },
            );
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
        if self.submitting_images.contains(&session_id) {
            return;
        }
        if self
            .draft_images
            .get(&session_id)
            .is_some_and(|images| !images.is_empty())
        {
            self.submit_draft_images(session_id, text.to_string(), Some(mode), window, cx);
            return;
        }
        if text.trim().is_empty() {
            return;
        }
        match runtime.submit_follow_up(&session_id, "你", text.as_str(), Vec::new(), mode) {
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

    pub(super) fn submit_draft_images(
        &mut self,
        id: String,
        text: String,
        mode: Option<FollowUpMode>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        if !self.submitting_images.insert(id.clone()) {
            return;
        }
        let batch = self.draft_images[&id].clone();
        let sources = batch
            .iter()
            .cloned()
            .map(tether_core::PromptImageSource::Draft)
            .collect();
        let session_id = id.clone();
        let prompt = text.clone();
        let submit = cx.background_spawn(async move {
            runtime.submit_image_sources(
                &session_id,
                "你".into(),
                prompt,
                sources,
                mode,
                None,
                None,
            )
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = submit.await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.submitting_images.remove(&id);
                match result {
                    Ok(_) => {
                        if let Some(images) = view.draft_images.get_mut(&id) {
                            images.retain(|image| !batch.iter().any(|old| Arc::ptr_eq(old, image)));
                            if images.is_empty() {
                                view.draft_images.remove(&id);
                            }
                        }
                        if let Some(input) = view.drafts.get(&id) {
                            if input.read(cx).value().as_str() == text {
                                input.update(cx, |input, cx| input.set_value("", window, cx));
                            }
                        }
                        if let Some(viewport) = view.session_viewports.get(&id) {
                            viewport.scroll_to_latest();
                        }
                    }
                    Err(error) => view.toast(ToastKind::Warning, format!("发送失败：{error}"), cx),
                }
                cx.notify();
            });
        })
        .detach();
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
        let Some(id) = self.state.active().map(|row| row.session.id.clone()) else {
            return;
        };
        self.open_session_terminal(&id, cx);
    }

    pub(super) fn open_session_terminal(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        let Some(row) = self.state.sessions.iter().find(|row| row.session.id == id) else {
            self.toast(ToastKind::Warning, "找不到终端对应的会话", cx);
            return;
        };
        let Some(command) = runtime.terminal_handoff_command(id) else {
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

    pub(super) fn toggle_event(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(session) = self.state.active() else {
            return;
        };
        if self.expanded_events.remove(id).is_none() {
            self.expanded_events
                .insert(id.to_owned(), session.session.id.clone());
        }
        cx.notify();
    }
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
