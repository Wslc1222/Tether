use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::Input,
        label::Label,
        ActiveTheme, Disableable, Icon, Selectable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{Session, SessionEvent, SessionEventKind, SessionStatus};

use crate::icons::AppIcon;

use super::{pill, pill_with_colors, status_dot, TetherWindow, View};

impl TetherWindow {
    pub(super) fn session_list(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        v_flex()
            .w(px(224.))
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(Label::new("会话").px_4().pt_4().pb_3().font_semibold())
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
                        v_flex()
                            .id(SharedString::from(workspace.id.clone()))
                            .gap_1()
                            .child(
                                h_flex()
                                    .px_2()
                                    .pb_1()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(Icon::new(AppIcon::FolderClosed).size(px(14.)))
                                    .child(
                                        Label::new(workspace.name.clone())
                                            .text_color(theme.muted_foreground),
                                    ),
                            )
                            .children(
                                self.state
                                    .sessions
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, timeline)| {
                                        timeline.session.workspace_id == workspace.id
                                    })
                                    .map(|(index, timeline)| {
                                        self.session_row(index, &timeline.session, cx)
                                    }),
                            )
                    })),
            )
    }

    fn session_row(&self, index: usize, session: &Session, cx: &Context<Self>) -> Button {
        let (status, color) = session_status(session.status, cx);
        let source = self.state.origin_label(&session.origin);
        let selected = index == self.state.selected_session && self.view == View::Command;
        let source_label = format!("{source} · {}", session.runner_id);
        let source_pill = if selected {
            let theme = cx.theme();
            pill_with_colors(
                source_label,
                theme.background.opacity(0.5),
                theme.muted_foreground.blend(theme.foreground.opacity(0.2)),
            )
        } else {
            pill(source_label, cx)
        };
        Button::new(("session", index))
            .ghost()
            .w_full()
            .h(px(56.))
            .px_2()
            .selected(selected)
            .tooltip(format!("{} · {status}", session.title))
            .accessibility_label(format!(
                "{}，{source}，{}，{status}",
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
                    .child(h_flex().child(source_pill)),
            )
            .on_click(cx.listener(move |view, _, _, cx| {
                if view.state.selected_session != index {
                    view.state.selected_session = index;
                    view.timeline_scroll.set_offset(point(px(0.), px(0.)));
                }
                view.view = View::Command;
                view.feedback = None;
                cx.notify();
            }))
    }

    pub(super) fn session_metadata(&self, session: &Session, cx: &App) -> Div {
        let source = self.state.origin_label(&session.origin);
        let (status, color) = session_status(session.status, cx);
        h_flex()
            .gap_3()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(pill(format!("{source} · {}", session.runner_id), cx))
            .child(
                h_flex()
                    .gap_1p5()
                    .child(status_dot(color))
                    .child(Label::new(status).text_color(cx.theme().muted_foreground)),
            )
    }

    pub(super) fn conversation(&self, cx: &Context<Self>) -> Div {
        let input = &self.drafts[self.state.selected_session];
        let events = &self.state.active().events;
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
                                    Label::new("暂无会话事件")
                                        .text_color(cx.theme().muted_foreground),
                                )
                            })
                            .children(events.iter().map(|event| self.event(event, cx))),
                    ),
            )
            .child(
                div()
                    .px_6()
                    .py_4()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .w_full()
                            .max_w(px(704.))
                            .mx_auto()
                            .gap_2()
                            .child(Input::new(input).flex_1().min_w_0().aria_label("输入指令"))
                            .child(
                                Button::new("send-prompt")
                                    .primary()
                                    .icon(Icon::new(AppIcon::ArrowUp))
                                    .label("发送")
                                    .disabled(input.read(cx).value().trim().is_empty())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.submit_prompt(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    pub(super) fn submit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = &self.drafts[self.state.selected_session];
        if self.state.append_prompt(&input.read(cx).value()) {
            input.update(cx, |state, cx| {
                state.set_value("", window, cx);
                state.focus(window, cx);
            });
            self.timeline_scroll.scroll_to_bottom();
            self.feedback = Some("已追加到当前会话".into());
            cx.notify();
        }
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
            } => {
                let detail = if changed_files.is_empty() {
                    summary.clone()
                } else {
                    format!("{summary}\n{}", changed_files.join("\n"))
                };
                message(AppIcon::Check, "已完成", &detail, cx)
            }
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
