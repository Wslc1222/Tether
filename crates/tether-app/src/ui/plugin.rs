use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::Button,
        input::{Input, InputEvent, InputState},
        label::Label,
        text::TextView,
        ActiveTheme, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_plugins::UiNode;

use super::{pill, TetherWindow};

pub(super) const DEMO_PLUGIN_NAME: &str = "示例状态面板";

impl TetherWindow {
    pub(super) fn plugin_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !self.plugin_open {
            return None;
        }
        let running = self.state.running_count();
        let root = UiNode::Card {
            title: Some("会话状态".into()),
            children: vec![
                UiNode::Row {
                    children: vec![
                        UiNode::Text {
                            value: format!("{} 个会话", self.state.sessions.len()),
                            muted: false,
                        },
                        UiNode::Badge {
                            label: format!("{running} 个运行中"),
                            tone: (running > 0).then(|| "info".into()),
                        },
                    ],
                },
                UiNode::Button {
                    label: "刷新状态".into(),
                    action_id: "refresh".into(),
                },
            ],
        };
        let tree = self.render_plugin_node(&root, "right-panel".into(), window, cx);
        Some(
            v_flex()
                .w(px(236.))
                .flex_shrink_0()
                .bg(cx.theme().sidebar)
                .border_l_1()
                .border_color(cx.theme().sidebar_border)
                .child(
                    Label::new(DEMO_PLUGIN_NAME)
                        .px_4()
                        .pt_4()
                        .pb_3()
                        .font_semibold(),
                )
                .child(
                    div()
                        .id("plugin-content")
                        .flex_1()
                        .min_h_0()
                        .px_4()
                        .pb_4()
                        .overflow_y_scroll()
                        .child(tree),
                ),
        )
    }

    fn render_plugin_node(
        &mut self,
        node: &UiNode,
        path: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            UiNode::Row { children }
            | UiNode::Column { children }
            | UiNode::Card { children, .. } => {
                let container = match node {
                    UiNode::Row { .. } => h_flex().flex_wrap().gap_2(),
                    UiNode::Card { title, .. } => v_flex()
                        .gap_3()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .children(
                            title
                                .as_ref()
                                .map(|title| Label::new(title.clone()).font_semibold()),
                        ),
                    _ => v_flex().gap_3(),
                };
                container
                    .id(path.clone())
                    .children(children.iter().enumerate().map(|(index, child)| {
                        self.render_plugin_node(child, format!("{path}/{index}").into(), window, cx)
                    }))
                    .into_any_element()
            }
            UiNode::Text { value, muted } => Label::new(value.clone())
                .id(path)
                .text_sm()
                .when(*muted, |this| this.text_color(cx.theme().muted_foreground))
                .into_any_element(),
            UiNode::Badge { label, tone } => {
                let theme = cx.theme();
                let tint = match tone.as_deref() {
                    Some("info") => Some(theme.info),
                    Some("success") => Some(theme.success),
                    Some("warning") => Some(theme.warning),
                    Some("danger") => Some(theme.danger),
                    _ => None,
                };
                pill(label.clone(), cx)
                    .id(path)
                    .when_some(tint, |this, tint| this.bg(tint.opacity(0.15)))
                    .into_any_element()
            }
            UiNode::Markdown { content } => {
                TextView::markdown(path, content.clone()).into_any_element()
            }
            UiNode::Button { label, action_id } => {
                let action_id = action_id.clone();
                Button::new(path)
                    .outline()
                    .small()
                    .label(label.clone())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.report_plugin_action(&action_id, cx);
                    }))
                    .into_any_element()
            }
            UiNode::Input {
                placeholder,
                action_id,
                value,
            } => {
                let input = self.plugin_inputs.entry(path).or_insert_with(|| {
                    let input = cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(placeholder.clone())
                            .default_value(value.clone())
                    });
                    let action_id = action_id.clone();
                    cx.subscribe_in(&input, window, move |view, _, event, _, cx| {
                        if matches!(
                            event,
                            InputEvent::PressEnter {
                                secondary: false,
                                shift: false
                            }
                        ) {
                            view.report_plugin_action(&action_id, cx);
                        }
                    })
                    .detach();
                    input
                });
                Input::new(input)
                    .aria_label(placeholder.clone())
                    .into_any_element()
            }
            UiNode::Tabs { .. }
            | UiNode::Table { .. }
            | UiNode::LogList { .. }
            | UiNode::Select { .. } => div().id(path).into_any_element(),
        }
    }

    fn report_plugin_action(&mut self, action_id: &str, cx: &mut Context<Self>) {
        self.feedback = Some(format!("已收到插件操作 · {action_id}").into());
        cx.notify();
    }
}
