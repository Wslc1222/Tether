use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::{InputEvent, Textarea, TextareaState},
        label::Label,
        ActiveTheme, Disableable, Icon, Selectable, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{Session, SessionEvent, SessionEventKind, SessionStatus};

use crate::{icons::AppIcon, state::origin_label, terminal};

use super::{pill, pill_with_colors, status_dot, TetherWindow, View};

impl TetherWindow {
    pub(super) fn session_list(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let selected_id = self
            .state
            .active()
            .filter(|_| self.conversation_visible())
            .map(|row| row.session.id.as_str());
        v_flex()
            .w(px(224.))
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                h_flex()
                    .justify_between()
                    .px_4()
                    .pt_3()
                    .pb_3()
                    .child(Label::new("会话").font_semibold())
                    .child(
                        Button::new("new-session")
                            .ghost()
                            .small()
                            .icon(Icon::new(AppIcon::Plus))
                            .label("新建")
                            .accessibility_label("新建会话")
                            .disabled(self.state.workspaces.is_empty() || self.runtime.is_none())
                            .on_click(cx.listener(|view, _, _, cx| view.begin_session(None, cx))),
                    ),
            )
            .child(
                v_flex()
                    .id("sessions")
                    .flex_1()
                    .min_h_0()
                    .gap_4()
                    .px_2()
                    .pb_3()
                    .overflow_y_scroll()
                    .children(self.state.workspaces.iter().map(|workspace| {
                        let workspace_id = workspace.id.clone();
                        v_flex()
                            .id(SharedString::from(workspace.id.clone()))
                            .gap_1()
                            .child(
                                h_flex()
                                    .px_2()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(Icon::new(AppIcon::FolderClosed).size(px(14.)))
                                    .child(
                                        Label::new(workspace.name.clone())
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(theme.muted_foreground),
                                    )
                                    .child(
                                        Button::new("add-session")
                                            .ghost()
                                            .xsmall()
                                            .icon(Icon::new(AppIcon::Plus))
                                            .tooltip("在此工作区新建会话")
                                            .accessibility_label(format!(
                                                "在 {} 新建会话",
                                                workspace.name
                                            ))
                                            .disabled(self.runtime.is_none())
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.begin_session(Some(workspace_id.as_str()), cx);
                                            })),
                                    ),
                            )
                            .children(
                                self.state
                                    .sessions
                                    .iter()
                                    .filter(|row| row.session.workspace_id == workspace.id)
                                    .map(|row| {
                                        Self::session_row(
                                            &row.session,
                                            selected_id == Some(row.session.id.as_str()),
                                            cx,
                                        )
                                    }),
                            )
                    })),
            )
    }

    fn session_row(session: &Session, selected: bool, cx: &Context<Self>) -> Button {
        let theme = cx.theme();
        let (status, color) = session_status(session.status, cx);
        let source = origin_label(&session.origin);
        let unread = if session.unread { "，未读" } else { "" };
        let source_label = format!("{source} · {}", session.runner_id);
        let source_pill = if selected {
            pill_with_colors(
                source_label,
                theme.background.opacity(0.5),
                theme.muted_foreground.blend(theme.foreground.opacity(0.2)),
            )
        } else {
            pill(source_label, cx)
        };
        let id = session.id.clone();
        Button::new(SharedString::from(id.clone()))
            .ghost()
            .w_full()
            .h(px(56.))
            .px_2()
            .selected(selected)
            .tooltip(format!("{} · {status}{unread}", session.title))
            .accessibility_label(format!(
                "{}，{source}，{}，{status}{unread}",
                session.title, session.runner_id
            ))
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                Label::new(session.title.clone())
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_medium(),
                            )
                            .child(status_dot(color)),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .min_w_0()
                            .child(source_pill)
                            .when(session.unread, |this| {
                                this.child(
                                    Label::new("未读")
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(theme.info),
                                )
                            }),
                    ),
            )
            .on_click(cx.listener(move |view, _, window, cx| view.select_session(&id, window, cx)))
    }

    pub(super) fn session_metadata(&self, session: &Session, cx: &App) -> Div {
        let source = origin_label(&session.origin);
        let (status, color) = session_status(session.status, cx);
        let theme = cx.theme();
        h_flex()
            .flex_wrap()
            .gap_2()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(pill(format!("{source} · {}", session.runner_id), cx))
            .child(
                h_flex()
                    .gap_1p5()
                    .child(status_dot(color))
                    .child(Label::new(status).text_color(theme.muted_foreground)),
            )
            .children(session.model.as_ref().map(|model| {
                Label::new(model.clone())
                    .min_w_0()
                    .truncate()
                    .text_color(theme.muted_foreground)
            }))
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
                        .placeholder("输入指令")
                });
                let id = id.to_owned();
                cx.subscribe_in(&input, window, move |view, _, event, window, cx| {
                    if !view.conversation_visible()
                        || !view.state.active().is_some_and(|row| row.session.id == id)
                    {
                        return;
                    }
                    match event {
                        InputEvent::Change => cx.notify(),
                        InputEvent::PressEnter {
                            secondary: false,
                            shift: false,
                        } => {
                            view.submit_prompt(window, cx);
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
        let scroll = self
            .state
            .active()
            .is_none_or(|row| row.session.id != id || row.session.unread);
        if let Err(error) = self.state.select(runtime, id) {
            self.feedback = Some(format!("打开会话失败：{error}").into());
            cx.notify();
            return;
        }
        self.show_view(View::Command, cx);
        self.draft(id, window, cx)
            .update(cx, |input, cx| input.focus(window, cx));
        if scroll {
            self.timeline_scroll.scroll_to_bottom();
        }
    }

    pub(super) fn conversation(&self, cx: &Context<Self>) -> Div {
        if let Some(form) = &self.session_form {
            return self.new_session_form(form, cx);
        }
        let Some(row) = self.state.active().filter(|_| self.runtime.is_some()) else {
            return self.empty_console(cx);
        };
        let input = &self.drafts[&row.session.id];
        let events = row.events();
        let running = row.session.status == SessionStatus::Running;
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("timeline")
                    .flex_1()
                    .min_h_0()
                    .px_6()
                    .py_6()
                    .overflow_y_scroll()
                    .track_scroll(&self.timeline_scroll)
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(704.))
                            .mx_auto()
                            .gap_5()
                            .when(events.is_empty(), |this| {
                                this.child(
                                    Label::new("发送一条指令开始对话")
                                        .text_color(cx.theme().muted_foreground),
                                )
                            })
                            .children(events.iter().map(|event| self.event(event, cx)))
                            .children(row.save_error.as_ref().map(|error| {
                                message(AppIcon::CircleAlert, "保存请求结果失败", error, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .px_6()
                    .py_4()
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .w_full()
                            .max_w(px(704.))
                            .mx_auto()
                            .items_end()
                            .gap_2()
                            .child(
                                Textarea::new(input)
                                    .flex_1()
                                    .min_w_0()
                                    .aria_label("输入指令"),
                            )
                            .child(if running {
                                Button::new("stop-prompt")
                                    .outline()
                                    .icon(Icon::new(AppIcon::Square))
                                    .label(if row.stopping {
                                        "正在停止…"
                                    } else {
                                        "停止"
                                    })
                                    .disabled(row.stopping)
                                    .on_click(cx.listener(|view, _, _, cx| view.cancel_session(cx)))
                            } else {
                                Button::new("send-prompt")
                                    .primary()
                                    .icon(Icon::new(AppIcon::ArrowUp))
                                    .label("发送")
                                    .disabled(input.read(cx).value().trim().is_empty())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.submit_prompt(window, cx);
                                    }))
                            }),
                    ),
            )
    }

    fn submit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.conversation_visible() {
            return;
        }
        let (Some(runtime), Some(row)) = (&self.runtime, self.state.active()) else {
            return;
        };
        let input = &self.drafts[&row.session.id];
        match self.state.submit_prompt(runtime, &input.read(cx).value()) {
            Ok(true) => {
                input.update(cx, |state, cx| {
                    state.set_value("", window, cx);
                    state.focus(window, cx);
                });
                self.timeline_scroll.scroll_to_bottom();
                self.feedback = None;
            }
            Ok(false) => return,
            Err(error) => self.feedback = Some(format!("发送失败：{error}").into()),
        }
        cx.notify();
    }

    fn cancel_session(&mut self, cx: &mut Context<Self>) {
        let (Some(runtime), Some(row)) = (&self.runtime, self.state.active_mut()) else {
            return;
        };
        if !row.stopping && row.session.status == SessionStatus::Running {
            if runtime.cancel_session(&row.session.id) {
                row.stopping = true;
                self.feedback = None;
            } else {
                self.feedback = Some("当前会话的请求已结束".into());
            }
            cx.notify();
        }
    }

    pub(super) fn open_terminal(&mut self, cx: &mut Context<Self>) {
        let (Some(runtime), Some(row)) = (&self.runtime, self.state.active()) else {
            return;
        };
        let Some(command) = runtime.terminal_handoff_command(&row.session.id) else {
            self.feedback = Some(
                if row.session.external_session_id.is_some() {
                    "当前会话无法在系统终端接管"
                } else if row.session.status == SessionStatus::Running {
                    "当前会话正在启动，尚未产生原生终端会话 ID"
                } else {
                    "当前会话尚未产生原生终端会话 ID，请先发送一条指令"
                }
                .into(),
            );
            cx.notify();
            return;
        };

        self.feedback = Some("正在打开系统终端…".into());
        let open = cx.background_spawn(async move { terminal::open(&command) });
        cx.spawn(async move |view, cx| {
            let result = open.await;
            let _ = view.update(cx, |view, cx| {
                view.feedback = Some(match result {
                    Ok(()) => "已在系统终端打开会话".into(),
                    Err(error) => format!("打开系统终端失败：{error}").into(),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn event(&self, event: &SessionEvent, cx: &Context<Self>) -> Stateful<Div> {
        let content = match &event.kind {
            SessionEventKind::Prompt { sender, text } => {
                message(AppIcon::UserRound, format!("{sender} · 指令"), text, cx)
            }
            SessionEventKind::AssistantDelta { text } => message(AppIcon::Bot, "助手", text, cx),
            SessionEventKind::ThoughtDelta { text } => {
                self.disclosure(&event.id, AppIcon::Brain, "思考摘要", text, None, cx)
            }
            SessionEventKind::ToolCall {
                tool_name,
                summary,
                ok,
            } => {
                let status = match ok {
                    Some(true) => "成功",
                    Some(false) => "失败",
                    None => "进行中",
                };
                self.disclosure(
                    &event.id,
                    AppIcon::Wrench,
                    format!("工具调用 · {tool_name}"),
                    summary,
                    Some(status),
                    cx,
                )
            }
            SessionEventKind::Completed {
                summary,
                changed_files,
            } => v_flex()
                .gap_3()
                .child(message(AppIcon::Check, "已完成", summary, cx))
                .when(!changed_files.is_empty(), |this| {
                    this.child(
                        v_flex()
                            .ml(px(40.))
                            .gap_1()
                            .child(Label::new("变更文件").text_sm().font_medium())
                            .children(changed_files.iter().enumerate().map(|(index, file)| {
                                Label::new(file.clone())
                                    .id(("changed-file", index))
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                            })),
                    )
                }),
            SessionEventKind::Failed { message: text } => {
                message(AppIcon::CircleAlert, "失败", text, cx)
            }
            SessionEventKind::Cancelled => message(AppIcon::CircleSlash, "已取消", "", cx),
        };
        div()
            .id(SharedString::from(event.id.clone()))
            .child(content)
    }

    fn disclosure(
        &self,
        id: &str,
        icon: AppIcon,
        title: impl Into<SharedString>,
        detail: &str,
        status: Option<&'static str>,
        cx: &Context<Self>,
    ) -> Div {
        let expanded = self.expanded_events.contains(id);
        let id = id.to_owned();
        let title = title.into();
        let chevron = if expanded {
            AppIcon::ChevronDown
        } else {
            AppIcon::ChevronRight
        };
        v_flex()
            .ml(px(40.))
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("disclosure")
                    .ghost()
                    .w_full()
                    .h_8()
                    .px_2()
                    .toggled(expanded)
                    .accessibility_label(title.clone())
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .child(Icon::new(chevron).size(px(14.)))
                            .child(Icon::new(icon).size(px(14.)))
                            .child(Label::new(title).min_w_0().flex_1().truncate())
                            .children(status.map(|status| {
                                Label::new(status)
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                            })),
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if !view.expanded_events.remove(&id) {
                            view.expanded_events.insert(id.clone());
                        }
                        cx.notify();
                    })),
            )
            .when(expanded, |this| {
                this.child(
                    Label::new(detail.to_owned())
                        .px_3()
                        .pb_3()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground),
                )
            })
    }
}

fn session_status(status: SessionStatus, cx: &App) -> (&'static str, Hsla) {
    let theme = cx.theme();
    match status {
        SessionStatus::Idle => ("空闲", theme.muted_foreground),
        SessionStatus::Running => ("运行中", theme.info),
        SessionStatus::Completed => ("已完成", theme.success),
        SessionStatus::Failed => ("失败", theme.danger),
        SessionStatus::Cancelled => ("已取消", theme.warning),
    }
}

fn message(icon: AppIcon, title: impl Into<SharedString>, text: &str, cx: &App) -> Div {
    h_flex()
        .items_start()
        .gap_3()
        .child(
            h_flex()
                .size(px(28.))
                .flex_shrink_0()
                .justify_center()
                .rounded_md()
                .bg(cx.theme().muted)
                .child(Icon::new(icon).size(px(15.))),
        )
        .child(
            v_flex()
                .gap_1()
                .flex_1()
                .min_w_0()
                .child(Label::new(title).text_sm().font_semibold())
                .when(!text.is_empty(), |this| {
                    this.child(Label::new(text.to_owned()).line_height(relative(1.6)))
                }),
        )
}
