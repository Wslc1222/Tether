use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::{Textarea, TextareaState},
        label::Label,
        ActiveTheme, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::icons::AppIcon;

use super::super::{
    icon_button, motion,
    palette::{tabular_numbers, Elevation, RADIUS_CARD, RADIUS_CONTROL},
    Palette, CHROME_TOP,
};

mod question;
pub(in crate::ui) use question::{question_card, QuestionCard, QuestionDraft};

pub(in crate::ui) struct Dock {
    pub question: Option<Stateful<Div>>,
    pub switcher: Option<Div>,
    pub queue: Option<Div>,
    pub approval: Option<Stateful<Div>>,
    pub frame: Div,
    pub footer: Option<AnyElement>,
}

impl Dock {
    pub fn render(
        self,
        id: impl Into<ElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let id = id.into();
        let column = super::timeline::ReadingColumn::new(id.clone(), window, cx);
        let viewport_height = window.viewport_size().height;
        let controls_height = viewport_height * 0.36;
        let question_height = controls_height - px(if self.switcher.is_some() { 48. } else { 8. });
        let controls = window.with_element_namespace(id.clone(), |window| {
            [
                (
                    "question",
                    self.question
                        .map(|el| el.max_h(question_height).into_any_element()),
                ),
                ("switcher", self.switcher.map(IntoElement::into_any_element)),
                ("queue", self.queue.map(IntoElement::into_any_element)),
                ("approval", self.approval.map(IntoElement::into_any_element)),
            ]
            .into_iter()
            .filter_map(|(key, child)| control_reveal(key, child, window, cx))
            .collect::<Vec<_>>()
        });
        v_flex()
            .id(id)
            .debug_selector(|| "composer-dock".into())
            .relative()
            .w_full()
            .min_h_0()
            // 固定输入区只使用视口的一部分，超额内容在控制卡区域滚动。
            .max_h((viewport_height - px(crate::ui::ISLAND_TOP + CHROME_TOP)) * 0.75)
            .flex_shrink_0()
            .pl(column.left)
            .pr(column.right)
            .child(column.measure)
            .pb(px(28.))
            .child(
                v_flex()
                    .min_h_0()
                    .w_full()
                    .max_w(column.limit)
                    .mx_auto()
                    .when(!controls.is_empty(), |dock| {
                        dock.child(
                            v_flex()
                                .id("composer-controls")
                                .debug_selector(|| "composer-controls".into())
                                .max_h(controls_height)
                                .min_h_0()
                                .overflow_y_scroll()
                                .children(controls),
                        )
                    })
                    .child(self.frame.flex_shrink_0())
                    .children(
                        self.footer
                            .map(|footer| div().flex_shrink_0().child(footer)),
                    ),
            )
    }
}

pub(in crate::ui) fn control_reveal(
    key: impl Into<ElementId>,
    child: Option<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let key = key.into();
    let progress = motion::presence(
        key.clone(),
        child.is_some(),
        cx.theme().motion_tokens().duration_normal,
        window,
        cx,
    );
    if !progress.should_render() || cx.reduce_motion() {
        return child;
    }
    let height = window
        .use_keyed_state((key.clone(), "height"), cx, |_, _| {
            Rc::new(Cell::new(px(0.)))
        })
        .read(cx)
        .clone();
    match child {
        Some(child) => Some(motion::reveal(
            (key, "reveal"),
            progress.progress,
            div().relative().child(child).child(
                canvas(
                    move |bounds, _, _| height.set(bounds.size.height),
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0(),
            ),
        )),
        None => Some(div().h(height.get() * progress.progress).into_any_element()),
    }
}

pub(in crate::ui) fn frame(
    id: impl Into<ElementId>,
    focused: bool,
    surface: Option<tether_plugins::ui::ChatComposerSurface>,
    palette: Palette,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let tinted = surface == Some(tether_plugins::ui::ChatComposerSurface::Tinted);
    let color = gpui_kit::base::motion::transition(
        id.into(),
        if focused {
            palette.accent
        } else if tinted {
            palette
                .island_border
                .blend(
                    palette
                        .accent
                        .opacity(0.10),
                )
        } else {
            palette.island_border
        },
        gpui_kit::base::motion::Transition::new(motion::HOVER)
            .easing(cx.theme().motion_tokens().easing_move.clone()),
        window,
        cx,
    );
    v_flex()
        .debug_selector(|| "composer".into())
        .w_full()
        .min_h(px(48.))
        .mx_auto()
        .pb(px(5.))
        .map(|shell| crate::ui::raised(shell, palette, 18., Elevation::Raised))
        .border_color(color)
        .bg(if tinted {
            palette
                .surface_bg
                .blend(
                    palette
                        .accent
                        .opacity(if palette.is_dark { 0.03 } else { 0.028 }),
                )
        } else {
            palette.surface_bg
        })
}

// 输入控件自己处理文字、光标、IME 和自动增高。外层只依赖发送状态与光标所在的命令。
pub(in crate::ui) struct DraftEditor {
    input: Entity<TextareaState>,
    pub focus: FocusHandle,
    pub has_text: bool,
    slash: Option<(usize, usize, String)>,
    clear_slash: Cell<bool>,
}

impl DraftEditor {
    pub fn mount(input: &Entity<TextareaState>, window: &mut Window, cx: &mut App) -> Entity<Self> {
        window.use_keyed_state(("draft-editor", input.entity_id()), cx, |_, cx| {
            let state = input.read(cx);
            let mut editor = Self {
                input: input.clone(),
                focus: state.focus_handle(cx),
                has_text: false,
                slash: None,
                clear_slash: Cell::new(true),
            };
            editor.update_controls(state);
            cx.observe(input, |editor: &mut Self, input, cx| {
                if editor.update_controls(input.read(cx)) {
                    cx.notify();
                }
            })
            .detach();
            editor
        })
    }

    fn update_controls(&mut self, input: &TextareaState) -> bool {
        let has_text = input.text().chars().any(|ch| !ch.is_whitespace());
        let slash = if input.selected_range().is_empty()
            && input.text().chunks().any(|part| part.contains('/'))
        {
            let text = input.value();
            let cursor = input.cursor();
            tether_core::slash_completion_range(&text, cursor)
                .map(|range| (range.start, cursor, text[range].to_owned()))
        } else {
            None
        };
        if self.has_text == has_text && self.slash == slash {
            return false;
        }
        if self.slash.is_some() && slash.is_none() {
            self.clear_slash.set(true);
        }
        self.has_text = has_text;
        self.slash = slash;
        true
    }

    pub fn refresh_slash(&self) -> bool {
        self.clear_slash.replace(false) || self.slash.is_some()
    }
}

impl Render for DraftEditor {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        editor(&self.input)
    }
}

pub(in crate::ui) fn editor(state: &Entity<TextareaState>) -> Textarea {
    Textarea::new(state)
        .appearance(false)
        .w_full()
        .min_w_0()
        .aria_label("输入消息")
}

pub(in crate::ui) fn editor_field() -> Div {
    div().min_w_0().px(px(10.)).pt(px(9.)).pb(px(4.))
}

pub(in crate::ui) fn toolbar(leading: impl IntoElement, trailing: impl IntoElement) -> Div {
    h_flex()
        .debug_selector(|| "composer-toolbar".into())
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .px(px(10.))
        .child(leading)
        .child(trailing)
}

pub(in crate::ui) fn footer() -> Div {
    h_flex().mt(px(5.)).mx_auto().w_full()
}

fn lane() -> Div {
    v_flex().w_full().mx_auto().mb_2()
}

pub(in crate::ui) fn reply_bar(label: &str, cancel: Button, palette: Palette) -> Div {
    h_flex()
        .debug_selector(|| "composer-reply".into())
        .gap_2()
        .mx_2()
        .mt_2()
        .pl_2()
        .pr_1()
        .rounded(RADIUS_CONTROL)
        .bg(palette.soft_bg)
        .child(
            Label::new(label.to_owned())
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(palette.text_secondary),
        )
        .child(cancel.flex_shrink_0())
}

pub(in crate::ui) fn control_switch(remaining: usize, next: Button, palette: Palette) -> Div {
    lane().child(
        h_flex()
            .debug_selector(|| "composer-next-control".into())
            .justify_between()
            .gap_2()
            .px_2()
            .rounded(RADIUS_CARD)
            .border_1()
            .border_color(palette.hairline)
            .bg(palette.surface_bg)
            .child(
                Label::new(format!("还有 {remaining} 项待处理"))
                    .font_features(tabular_numbers())
                    .text_xs()
                    .text_color(palette.text_secondary),
            )
            .child(next),
    )
}

pub(in crate::ui) fn queue_bar(
    title: &str,
    resume: Option<Button>,
    rows: impl IntoIterator<Item = Stateful<Div>>,
    palette: Palette,
) -> Div {
    lane()
        .debug_selector(|| "composer-queue".into())
        .flex_shrink_0()
        .px(px(10.))
        .py_1()
        .rounded(RADIUS_CARD)
        .border_1()
        .border_color(palette.hairline)
        .bg(palette.surface_bg)
        .child(
            h_flex()
                .h(px(24.))
                .justify_between()
                .child(
                    Label::new(title.to_owned())
                        .text_xs()
                        .text_color(palette.text_secondary),
                )
                .children(resume),
        )
        .child(
            v_flex()
                .id("composer-queue-items")
                .max_h(px(96.))
                .overflow_y_scroll()
                .children(rows),
        )
}

pub(in crate::ui) struct QueueRow<'a> {
    pub id: &'a str,
    pub target: Option<&'a str>,
    pub preview: &'a str,
    pub image_count: u32,
    pub paused_hint: Option<&'a str>,
    pub resume: Option<Button>,
    pub remove: Button,
}

impl QueueRow<'_> {
    pub fn render(self, palette: Palette) -> Stateful<Div> {
        h_flex()
            .id(SharedString::from(self.id.to_owned()))
            .h(px(24.))
            .gap_2()
            .children(self.target.map(|target| {
                Label::new(target.to_owned())
                    .text_xs()
                    .max_w(px(140.))
                    .truncate()
                    .font_semibold()
            }))
            .child(
                Label::new(self.preview.to_owned())
                    .id("summary")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs(),
            )
            .children((self.image_count > 0).then(|| {
                Label::new(format!("{} 张图片", self.image_count))
                    .id("image-count")
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .flex_shrink_0()
            }))
            .children(self.paused_hint.map(|hint| {
                Label::new(hint.to_owned())
                    .text_xs()
                    .text_color(palette.syntax_constant)
                    .flex_shrink_0()
            }))
            .children(self.resume)
            .child(self.remove.flex_shrink_0())
    }
}

pub(in crate::ui) fn remove_queued_button(id: &str, index: usize, label: String) -> Button {
    icon_button(
        SharedString::from(format!("remove-queued-prompt/{id}")),
        AppIcon::Close,
        "移除待发消息",
    )
    .size(px(22.))
    .accessibility_label(label)
    .debug_selector(move || format!("remove-queued-prompt:{index}"))
}

pub(in crate::ui) fn approval_option(index: usize, label: String, allow: bool) -> Button {
    let button = Button::new(("approval-option", index))
        .debug_selector(move || format!("approval-option:{index}"))
        .small()
        .label(label);
    if allow {
        button.outline()
    } else {
        button.ghost()
    }
}

pub(in crate::ui) fn approval_card(
    id: SharedString,
    title: &str,
    actor: Option<&str>,
    detail: Option<&str>,
    actions: impl IntoIterator<Item = AnyElement>,
    palette: Palette,
    cx: &App,
) -> Stateful<Div> {
    lane()
        .id(id)
        .debug_selector(|| "composer-approval".into())
        .flex_shrink_0()
        .gap_2()
        .p_3()
        .map(|card| crate::ui::raised(card, palette, 14., Elevation::Card))
        .bg(palette.surface_bg)
        .child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .min_w_0()
                .child(
                    h_flex()
                        .gap_2()
                        .min_w_0()
                        .child(
                            Icon::new(AppIcon::LockKeyhole)
                                .size(px(14.))
                                .text_color(palette.syntax_constant),
                        )
                        .children(actor.map(|actor| {
                            Label::new(actor.to_owned())
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(palette.text_secondary)
                        })),
                )
                .child(
                    Label::new(title.to_owned())
                        .flex_1()
                        .when(actor.is_some(), |label| label.flex_basis(px(460.)))
                        .min_w_0()
                        .whitespace_normal()
                        .font_semibold()
                        .text_sm(),
                ),
        )
        .children(detail.map(|detail| {
            div()
                .id("approval-detail")
                .debug_selector(|| "approval-detail".into())
                .max_h(px(88.))
                .overflow_y_scroll()
                .rounded(RADIUS_CONTROL)
                .bg(palette.soft_bg)
                .px_2()
                .py_1()
                .child(
                    Label::new(detail.to_owned())
                        .font_family(cx.theme().mono_font_family.clone())
                        .whitespace_normal()
                        .text_xs()
                        .text_color(palette.text_body),
                )
        }))
        .child(h_flex().flex_wrap().justify_end().gap_1().children(actions))
}
