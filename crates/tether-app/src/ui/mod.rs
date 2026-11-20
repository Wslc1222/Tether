mod plugin;
mod session;

use std::collections::{HashMap, HashSet};

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::{InputEvent, InputState},
        label::Label,
        ActiveTheme, Icon, Selectable, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_brains::BrainConnectionState;
use tether_core::AccessMode;

use crate::{
    icons::AppIcon,
    state::{DemoState, DEMO_PLUGIN_NAME},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Command,
    Bridge,
    Plugins,
    Settings,
}

impl View {
    fn title(self) -> &'static str {
        match self {
            Self::Command => "指挥台",
            Self::Bridge => "大脑桥接",
            Self::Plugins => "插件",
            Self::Settings => "设置",
        }
    }
}

pub(crate) struct TetherWindow {
    state: DemoState,
    view: View,
    drafts: Vec<Entity<InputState>>,
    expanded_events: HashSet<String>,
    timeline_scroll: ScrollHandle,
    plugin_open: bool,
    plugin_inputs: HashMap<SharedString, Entity<InputState>>,
    feedback: Option<SharedString>,
}

impl TetherWindow {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = DemoState::new();
        let drafts = (0..state.sessions.len())
            .map(|index| {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("输入指令"));
                cx.subscribe_in(&input, window, move |view, _, event, window, cx| {
                    if view.view != View::Command || view.state.selected_session != index {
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
            .collect();
        Self {
            state,
            view: View::Command,
            drafts,
            expanded_events: HashSet::new(),
            timeline_scroll: ScrollHandle::new(),
            plugin_open: false,
            plugin_inputs: HashMap::new(),
            feedback: None,
        }
    }

    fn rail(&self, cx: &Context<Self>) -> Div {
        let entries = [
            (View::Command, AppIcon::LayoutDashboard),
            (View::Bridge, AppIcon::Cable),
            (View::Plugins, AppIcon::Puzzle),
            (View::Settings, AppIcon::Settings),
        ];
        let theme = cx.theme();
        v_flex()
            .w(px(56.))
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .py_3()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .children(entries.map(|(view, icon)| {
                Button::new(view.title())
                    .ghost()
                    .size(px(36.))
                    .icon(Icon::new(icon))
                    .selected(self.view == view)
                    .tooltip(view.title())
                    .accessibility_label(view.title())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.view = view;
                        this.feedback = None;
                        cx.notify();
                    }))
            }))
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let session = &self.state.active().session;
        let in_session = self.view == View::Command;
        let title = if in_session {
            session.title.clone()
        } else {
            self.view.title().into()
        };
        let (plugin_label, plugin_icon) = if self.plugin_open {
            ("收起插件", AppIcon::PanelRightClose)
        } else {
            ("展开插件", AppIcon::PanelRightOpen)
        };
        h_flex()
            .flex_wrap()
            .justify_between()
            .gap_3()
            .px_6()
            .py_4()
            .flex_shrink_0()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .child(Label::new(title).text_size(px(20.)).font_semibold())
                    .when(in_session, |this| {
                        this.child(self.session_metadata(session, cx))
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .when(in_session, |this| {
                        this.child(
                            Button::new("terminal")
                                .outline()
                                .small()
                                .icon(Icon::new(AppIcon::Terminal))
                                .label("终端打开")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.feedback = Some("终端接管尚未接入".into());
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("toggle-plugin")
                            .outline()
                            .small()
                            .icon(Icon::new(plugin_icon))
                            .label(plugin_label)
                            .toggled(self.plugin_open)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.plugin_open = !view.plugin_open;
                                cx.notify();
                            })),
                    ),
            )
    }
}

impl Render for TetherWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.plugin_panel(window, cx);
        let theme = cx.theme();
        let details = || {
            v_flex()
                .id("details")
                .flex_1()
                .min_h_0()
                .px_6()
                .py_3()
                .overflow_y_scroll()
        };
        let body = match self.view {
            View::Command => self.conversation(cx).into_any_element(),
            View::Bridge => details()
                .children(self.state.brains.iter().map(|brain| {
                    let (label, color) = match brain.state {
                        BrainConnectionState::Disconnected => ("未连接", theme.muted_foreground),
                        BrainConnectionState::LocalReady => ("本地就绪", theme.info),
                        BrainConnectionState::Connected => ("已连接", theme.success),
                        BrainConnectionState::Error => ("连接异常", theme.danger),
                    };
                    details_row(
                        SharedString::from(brain.brain_id.clone()),
                        brain.display_name.clone(),
                        brain.detail.clone(),
                        h_flex()
                            .gap_2()
                            .child(status_dot(color))
                            .child(Label::new(label)),
                        cx,
                    )
                }))
                .into_any_element(),
            View::Plugins => details()
                .child(details_row(
                    "plugin-preview",
                    DEMO_PLUGIN_NAME,
                    None,
                    pill("右侧面板", cx),
                    cx,
                ))
                .into_any_element(),
            View::Settings => details()
                .child(Label::new("工作区权限").pt_2().font_semibold())
                .children(self.state.workspaces.iter().map(|workspace| {
                    let access = match workspace.access_mode {
                        AccessMode::ReadOnly => "只读",
                        AccessMode::AutoExecute => "自动执行",
                    };
                    details_row(
                        SharedString::from(workspace.id.clone()),
                        workspace.name.clone(),
                        Some(workspace.path.display().to_string()),
                        pill(access, cx),
                        cx,
                    )
                }))
                .into_any_element(),
        };

        v_flex()
            .size_full()
            .overflow_hidden()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(
                h_flex()
                    .items_stretch()
                    .flex_1()
                    .min_h_0()
                    .child(self.rail(cx))
                    .child(self.session_list(cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(self.header(cx))
                            .child(body),
                    )
                    .children(panel),
            )
            .child(
                h_flex()
                    .h_7()
                    .flex_shrink_0()
                    .justify_between()
                    .gap_3()
                    .px_4()
                    .bg(theme.sidebar)
                    .border_t_1()
                    .border_color(theme.border)
                    .text_xs()
                    .child(Label::new("内存演示").text_color(theme.muted_foreground))
                    .children(self.feedback.clone().map(Label::new)),
            )
    }
}

fn details_row(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    detail: Option<String>,
    badge: impl IntoElement,
    cx: &App,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .justify_between()
        .gap_4()
        .py_3()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            v_flex()
                .min_w_0()
                .gap_1()
                .child(Label::new(name).font_semibold())
                .children(detail.map(|text| {
                    Label::new(text)
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                })),
        )
        .child(div().flex_shrink_0().text_sm().child(badge))
}

fn pill(label: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    pill_with_colors(label, theme.muted, theme.muted_foreground)
}

fn pill_with_colors(label: impl Into<SharedString>, background: Hsla, foreground: Hsla) -> Div {
    div()
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .bg(background)
        .text_xs()
        .child(Label::new(label).text_color(foreground))
}

fn status_dot(color: Hsla) -> Div {
    div().size(px(7.)).flex_shrink_0().rounded_full().bg(color)
}
