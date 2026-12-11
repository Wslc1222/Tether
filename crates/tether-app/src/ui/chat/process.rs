use std::{borrow::Cow, rc::Rc, time::Duration};

use gpui_kit::{
    assets::IconNamed,
    base::{
        animation::cubic_bezier,
        h_flex,
        motion::{transition, Transition},
        v_flex,
    },
    component::{button::Button, label::Label, ActiveTheme, Disableable, Icon},
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{SessionEvent, SessionEventKind};
use tether_plugins::ui::{ChatProcessGroup, ChatProcessItem};

use crate::icons::AppIcon;

use super::super::{motion::quiet_button, palette::RADIUS_CONTROL, Palette, TetherWindow};

type Toggle = Rc<dyn Fn(&str, &mut App)>;

pub(in crate::ui) struct DisclosureState<'a> {
    pub scope: &'a str,
    pub expanded: &'a dyn Fn(&str) -> bool,
    pub toggle: Toggle,
}

pub(in crate::ui) struct ProcessRun<'a> {
    pub events: &'a [SessionEvent],
}

pub(in crate::ui) fn process_run(events: &[SessionEvent]) -> Option<ProcessRun<'_>> {
    let first = events.first()?;
    let count = events
        .iter()
        .enumerate()
        .take_while(|(index, event)| {
            (*index == 0 || (first.request_id.is_some() && first.request_id == event.request_id))
                && matches!(
                    event.kind,
                    SessionEventKind::ThoughtDelta { .. } | SessionEventKind::ToolCall { .. }
                )
        })
        .count();
    (count > 0).then_some(ProcessRun {
        events: &events[..count],
    })
}

struct Step<'a> {
    id: Cow<'a, str>,
    text: &'a str,
    tool: Option<(&'a str, Option<bool>)>,
}

impl<'a> ProcessRun<'a> {
    fn steps(&self) -> Vec<Step<'a>> {
        self.events
            .iter()
            .map(|event| {
                let (text, tool) = match &event.kind {
                    SessionEventKind::ThoughtDelta { text } => (text.as_str(), None),
                    SessionEventKind::ToolCall {
                        tool_name,
                        summary,
                        ok,
                    } => (summary.as_str(), Some((tool_name.as_str(), *ok))),
                    _ => unreachable!("过程条目仅包含思考或工具调用"),
                };
                Step {
                    id: Cow::Borrowed(&event.id),
                    text,
                    tool,
                }
            })
            .collect()
    }

    #[cfg(test)]
    pub(in crate::ui) fn header(&self, live: bool, at_tail: bool) -> (AppIcon, String, bool) {
        process_group_header(&self.steps(), live, at_tail)
    }
}

pub(in crate::ui) fn render_events(
    run: ProcessRun<'_>,
    live: bool,
    at_tail: bool,
    state: &DisclosureState<'_>,
    window: &mut Window,
    cx: &mut Context<TetherWindow>,
) -> Stateful<Div> {
    let steps = run.steps();
    if let [step] = steps.as_slice() {
        if step.tool.is_none() {
            return process_item(step, live, at_tail, state, window, cx);
        }
    }
    process_group(&run.events[0].id, &steps, live, at_tail, state, window, cx)
}

pub(in crate::ui) fn render_explicit(
    group: &ChatProcessGroup,
    state: &DisclosureState<'_>,
    window: &mut Window,
    cx: &mut Context<TetherWindow>,
) -> Option<Stateful<Div>> {
    let steps: Vec<_> = group
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let (id, text, tool) = match item {
                ChatProcessItem::Thought { id, text } => (id, text.as_str(), None),
                ChatProcessItem::ToolCall {
                    id,
                    tool_name,
                    summary,
                    ok,
                } => (id, summary.as_str(), Some((tool_name.as_str(), *ok))),
            };
            let item_id = id
                .as_deref()
                .map_or_else(|| format!("index:{index}"), |id| format!("id:{id}"));
            Step {
                id: Cow::Owned(format!("{}:{}/{item_id}", group.id.len(), group.id)),
                text,
                tool,
            }
        })
        .collect();
    (!steps.is_empty()).then(|| {
        process_group(
            &group.id,
            &steps,
            group.live,
            group.at_tail,
            state,
            window,
            cx,
        )
    })
}

fn process_group(
    id: &str,
    steps: &[Step<'_>],
    live: bool,
    at_tail: bool,
    state: &DisclosureState<'_>,
    window: &mut Window,
    cx: &mut Context<TetherWindow>,
) -> Stateful<Div> {
    let palette = Palette::current(cx);
    let key = format!("process-group:{id}");
    let expanded = (state.expanded)(&key);
    let progress = transition(
        format!("group-reveal/{}{key}", state.scope),
        if expanded { 1. } else { 0. },
        Transition::new(cx.theme().motion_tokens().duration_normal)
            .easing(cx.theme().motion_tokens().easing_move.clone()),
        window,
        cx,
    );
    let chevron = super::super::motion::chevron(
        SharedString::from(format!("group-chevron/{}{key}", state.scope)),
        expanded,
        window,
        cx,
    );
    let total = steps.len();
    let (icon, title, running) = process_group_header(steps, live, at_tail);
    let (status, status_color) = if running {
        ("执行中", palette.accent)
    } else {
        ("已完成", palette.text_secondary)
    };
    let button = Button::new("toggle-process-group")
        .debug_selector(|| key.clone())
        .w_full()
        .h(px(27.))
        .px(px(3.))
        .rounded(RADIUS_CONTROL)
        .toggled(expanded)
        .accessibility_label(format!("{title}，{status}"))
        .child(
            h_flex()
                .w_full()
                .gap(px(7.))
                .child(
                    chevron
                        .size(px(12.))
                        .flex_shrink_0()
                        .text_color(palette.text_secondary),
                )
                .child(
                    Icon::new(icon)
                        .size(px(13.))
                        .flex_shrink_0()
                        .text_color(if running {
                            palette.accent
                        } else {
                            palette.text_secondary
                        }),
                )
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
        .on_click({
            let key = key.clone();
            let toggle = state.toggle.clone();
            move |_, _, cx| toggle(&key, cx)
        });
    let button = quiet_button(
        button,
        SharedString::from(format!("disclosure-hover/{}{key}", state.scope)),
        (transparent_black(), palette.text_primary),
        window,
        cx,
    );
    v_flex()
        .id(SharedString::from(key))
        .child(button)
        .when(expanded || progress > 0., |el| {
            el.child(super::super::motion::reveal(
                "group-reveal",
                progress,
                v_flex()
                    .ml(px(20.))
                    .my_1()
                    .pl_2()
                    .gap(px(2.))
                    .border_l_1()
                    .border_color(palette.hairline)
                    .children(steps.iter().enumerate().map(|(index, event)| {
                        process_item(
                            event,
                            live,
                            index + 1 == total && at_tail,
                            state,
                            window,
                            cx,
                        )
                    })),
            ))
        })
}

fn process_item(
    step: &Step<'_>,
    live: bool,
    at_tail: bool,
    state: &DisclosureState<'_>,
    window: &mut Window,
    cx: &mut Context<TetherWindow>,
) -> Stateful<Div> {
    let palette = Palette::current(cx);
    let detail = step.text;
    let disclosure = match step.tool {
        None => Disclosure {
            icon: AppIcon::Sparkles,
            title: summary_line(detail).unwrap_or("思考摘要"),
            tool_name: None,
            detail,
            status: (
                if live && at_tail {
                    "归纳中"
                } else {
                    "已归纳"
                },
                palette.text_secondary,
            ),
        },
        Some((name, ok)) => Disclosure {
            icon: AppIcon::Wrench,
            title: summary_line(detail)
                .filter(|line| *line != name)
                .unwrap_or_default(),
            tool_name: Some(name),
            detail,
            status: match ok {
                Some(true) => ("已完成", palette.status_ok),
                Some(false) => ("失败", cx.theme().danger),
                None if live => ("执行中", palette.accent),
                None => ("已结束", palette.text_secondary),
            },
        },
    };
    div()
        .id(SharedString::from(step.id.to_string()))
        .child(disclosure_row(&step.id, disclosure, state, window, cx))
}
fn disclosure_row(
    id: &str,
    disclosure: Disclosure<'_>,
    state: &DisclosureState<'_>,
    window: &mut Window,
    cx: &mut Context<TetherWindow>,
) -> Div {
    let palette = Palette::current(cx);
    let expanded = (state.expanded)(id);
    let has_detail = !disclosure.detail.trim().is_empty();
    let progress = transition(
        SharedString::from(format!("disclosure/{}{id}", state.scope)),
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
        .rounded(RADIUS_CONTROL)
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
        .on_click({
            let id = id.to_owned();
            let toggle = state.toggle.clone();
            move |_, _, cx| toggle(&id, cx)
        });
    let button = quiet_button(
        button,
        SharedString::from(format!("disclosure-hover/{}{id}", state.scope)),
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
            el.child(super::super::motion::reveal(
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
                    .opacity(progress),
            ))
        })
}
struct Disclosure<'a> {
    icon: AppIcon,
    title: &'a str,
    tool_name: Option<&'a str>,
    detail: &'a str,
    status: (&'static str, Hsla),
}

fn process_group_header(steps: &[Step<'_>], live: bool, at_tail: bool) -> (AppIcon, String, bool) {
    let step_title = |name: &str, summary: &str| {
        summary_line(summary)
            .filter(|line| *line != name)
            .map_or_else(|| name.to_owned(), |line| format!("{name} {line}"))
    };
    if live {
        if let Some((name, detail)) = steps.iter().rev().find_map(|step| match step.tool {
            Some((name, None)) => Some((name, step.text)),
            _ => None,
        }) {
            return (
                AppIcon::Wrench,
                format!("正在执行 · {}", step_title(name, detail)),
                true,
            );
        }
        if let Some(step) = steps.last().filter(|step| at_tail && step.tool.is_none()) {
            let title = summary_line(step.text)
                .map_or_else(|| "正在思考".into(), |line| format!("正在思考 · {line}"));
            return (AppIcon::Sparkles, title, true);
        }
    }
    let tool_count = steps.iter().filter(|step| step.tool.is_some()).count();
    let thought_count = steps.len() - tool_count;
    let (icon, title) = match steps {
        [Step {
            tool: Some((name, _)),
            text,
            ..
        }] => (AppIcon::Wrench, step_title(name, text)),
        _ if tool_count == 0 => (AppIcon::Sparkles, format!("已归纳 {thought_count} 段思考")),
        _ if thought_count == 0 => (AppIcon::Wrench, format!("已执行 {tool_count} 个步骤")),
        _ => (AppIcon::Wrench, format!("已思考并执行 {tool_count} 个步骤")),
    };
    (icon, title, false)
}
pub(in crate::ui) fn summary_line(text: &str) -> Option<&str> {
    text.lines()
        .map(|line| line.trim().trim_matches(['#', '*', '_', '`', ' ']))
        .find(|line| !line.is_empty())
}
