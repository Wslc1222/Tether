use gpui_kit::{
    base::{h_flex, v_flex},
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::{Input, InputEvent, InputState},
        label::Label,
        Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{UserQuestion, UserQuestionAnswer, UserQuestionResponse};

use crate::icons::AppIcon;

use super::{lane, Palette, RADIUS_CARD};
use crate::ui::palette::RADIUS_MICRO;

#[derive(Default)]
struct QuestionSelection {
    selected: Vec<String>,
    custom_selected: bool,
}

impl QuestionSelection {
    fn click_preset(&mut self, value: &str, multi_select: bool, can_submit_all: bool) -> bool {
        let selected = self.selected.iter().position(|option| option == value);
        if multi_select {
            if let Some(index) = selected {
                self.selected.remove(index);
            } else {
                self.selected.push(value.into());
            }
        } else if selected.is_some() {
            return can_submit_all;
        } else {
            self.selected.clear();
            self.selected.push(value.into());
            self.custom_selected = false;
        }
        false
    }

    fn select_custom(&mut self, multi_select: bool) {
        self.custom_selected = true;
        if !multi_select {
            self.selected.clear();
        }
    }

    fn answered(&self, custom_text: &str) -> bool {
        !self.selected.is_empty() || !custom_text.trim().is_empty()
    }

    fn answer(&self, id: &str, custom_text: &str) -> UserQuestionAnswer {
        UserQuestionAnswer {
            id: id.into(),
            selected: self.selected.clone(),
            custom_text: (!custom_text.trim().is_empty()).then(|| custom_text.into()),
        }
    }
}

struct QuestionDraftField {
    selection: QuestionSelection,
    custom_input: Entity<InputState>,
}

pub(in crate::ui) struct QuestionDraft {
    questions: Vec<UserQuestion>,
    fields: Vec<QuestionDraftField>,
    scroll: ScrollHandle,
}

impl EventEmitter<UserQuestionResponse> for QuestionDraft {}

impl QuestionDraft {
    pub fn new(questions: &[UserQuestion], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let fields = questions
            .iter()
            .enumerate()
            .map(|(index, question)| {
                let custom_input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("输入补充内容…")
                        .masked(question.secret)
                });
                let multi_select = question.multi_select;
                cx.subscribe_in(
                    &custom_input,
                    window,
                    move |draft, input, event, window, cx| match event {
                        InputEvent::Change => {
                            if !input.read(cx).value().trim().is_empty() {
                                draft.fields[index].selection.select_custom(multi_select);
                            }
                            cx.notify();
                        }
                        InputEvent::PressEnter {
                            secondary: false,
                            shift: false,
                        } if input.update(cx, |input, cx| {
                            input.marked_text_range(window, cx).is_none()
                        }) =>
                        {
                            draft.submit(cx);
                        }
                        _ => {}
                    },
                )
                .detach();
                QuestionDraftField {
                    selection: QuestionSelection::default(),
                    custom_input,
                }
            })
            .collect();
        Self {
            questions: questions.to_vec(),
            fields,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn matches_questions(&self, questions: &[UserQuestion]) -> bool {
        self.questions == questions
    }

    fn answered_count(&self, cx: &App) -> usize {
        self.fields
            .iter()
            .filter(|field| {
                field
                    .selection
                    .answered(&field.custom_input.read(cx).value())
            })
            .count()
    }

    fn submit(&self, cx: &mut Context<Self>) {
        if !self.questions.is_empty() && self.answered_count(cx) == self.questions.len() {
            let answers = self
                .questions
                .iter()
                .zip(&self.fields)
                .map(|(question, field)| {
                    field
                        .selection
                        .answer(&question.id, &field.custom_input.read(cx).value())
                })
                .collect();
            cx.emit(UserQuestionResponse::Submitted(answers));
        }
    }

    #[cfg(test)]
    pub fn custom_input(&self, index: usize) -> &Entity<InputState> {
        &self.fields[index].custom_input
    }
}

pub(in crate::ui) struct QuestionCard<'a> {
    pub id: ElementId,
    pub title: Option<&'a str>,
    pub actor: Option<&'a str>,
    pub message: Option<&'a str>,
    pub can_skip: bool,
    pub extra_actions: Vec<AnyElement>,
}

pub(in crate::ui) fn question_card(
    entity: &Entity<QuestionDraft>,
    card: QuestionCard<'_>,
    palette: Palette,
    cx: &App,
) -> Stateful<Div> {
    let draft = entity.read(cx);
    let answered = draft.answered_count(cx);
    let total = draft.questions.len();
    let can_submit_all = answered == total;
    let hint = if total == 0 {
        "暂无可填写的问题".into()
    } else if total == 1 && !draft.questions[0].multi_select {
        "单击选中，再点已选项或点击「提交回答」".into()
    } else {
        format!("已回答 {answered}/{total} 题")
    };
    let scroll = draft.scroll.clone();
    let questions = draft
        .questions
        .iter()
        .zip(&draft.fields)
        .enumerate()
        .flat_map(|(index, (q, draft))| {
            let multi_select = q.multi_select;
            let choices = q
                .options
                .iter()
                .map(Some)
                .chain((q.allow_custom || q.options.is_empty()).then_some(None));
            let options = choices.enumerate().map(|(option_index, option)| {
                let value = option.map(|option| option.value.clone());
                let checked = value
                    .as_ref()
                    .map_or(draft.selection.custom_selected, |value| {
                        draft.selection.selected.contains(value)
                    });
                let label = option
                    .map_or("自行补充", |option| option.label.as_str())
                    .to_owned();
                let description = option.and_then(|option| option.description.clone());
                let show_hint = checked && can_submit_all && !multi_select && option.is_some();
                let variant = ButtonCustomVariant::new(cx)
                    .foreground(palette.text_primary)
                    .color(palette.accent.opacity(if checked { 0.55 } else { 0. }))
                    .hover(palette.accent.opacity(0.14))
                    .active(palette.accent.opacity(0.20));
                let indicator = div()
                    .size(px(14.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(if checked {
                        palette.accent
                    } else {
                        palette.text_secondary
                    })
                    .when(multi_select, |el| el.rounded(RADIUS_MICRO))
                    .when(!multi_select, |el| el.rounded_full())
                    .when(checked && multi_select, |indicator| {
                        indicator.bg(palette.accent).child(
                            Icon::new(AppIcon::Check)
                                .size(px(10.))
                                .text_color(palette.accent_foreground),
                        )
                    })
                    .when(checked && !multi_select, |indicator| {
                        indicator.child(div().size(px(6.)).rounded_full().bg(palette.accent))
                    });
                let entity = entity.clone();
                Button::new(("question-option", option_index))
                    .debug_selector(move || format!("question-option:{index}:{option_index}"))
                    .custom(variant)
                    .w_full()
                    .h_auto()
                    .min_h(px(30.))
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .accessibility_label(label.clone())
                    .toggled(checked)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .child(indicator)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(Label::new(label).text_sm())
                                    .children(description.map(|text| {
                                        Label::new(text)
                                            .text_xs()
                                            .text_color(palette.text_secondary)
                                    })),
                            )
                            .when(show_hint, |row| {
                                row.child(
                                    div()
                                        .debug_selector(|| "question-repeat-hint".into())
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(palette.accent)
                                        .child("再点一次提交"),
                                )
                            }),
                    )
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |draft, cx| {
                            let can_submit_all = draft.answered_count(cx) == draft.fields.len();
                            let field = &mut draft.fields[index];
                            if let Some(value) = &value {
                                if field
                                    .selection
                                    .click_preset(value, multi_select, can_submit_all)
                                {
                                    draft.submit(cx);
                                    return;
                                }
                                if !multi_select && !field.custom_input.read(cx).value().is_empty()
                                {
                                    field
                                        .custom_input
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                }
                            } else {
                                field.selection.select_custom(multi_select);
                                // 标题占第一个子项，每题随后占选项和文本框两个位置。
                                draft.scroll.scroll_to_item(index * 2 + 2);
                                field
                                    .custom_input
                                    .update(cx, |input, cx| input.focus(window, cx));
                            }
                            cx.notify();
                        });
                    })
            });
            let options = v_flex()
                .id(("question", index))
                .min_w_0()
                .flex_shrink_0()
                .when(index > 0, |question| question.mt_3())
                .gap_1()
                .children(
                    q.header
                        .as_ref()
                        .filter(|header| !header.is_empty() && **header != q.prompt)
                        .map(|header| {
                            Label::new(header.clone())
                                .text_xs()
                                .text_color(palette.text_secondary)
                        }),
                )
                .child(
                    Label::new(q.prompt.clone())
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM),
                )
                .children(options);
            let input = div().id(("question-freeform", index)).flex_shrink_0().when(
                draft.selection.custom_selected,
                |input| {
                    input.mt_1().pb_2().px_1().child(
                        div()
                            .debug_selector(move || format!("question-input:{index}"))
                            .w_full()
                            .child(
                                Input::new(&draft.custom_input)
                                    .w_full()
                                    .aria_label("输入补充内容"),
                            ),
                    )
                },
            );
            [options, input].map(IntoElement::into_any_element)
        });
    lane()
        .id(card.id)
        .debug_selector(|| "composer-question".into())
        .when(total > 0, |card| card.min_h(px(114.)))
        .rounded(RADIUS_CARD)
        .border_1()
        .border_color(palette.hairline)
        .bg(palette.surface_bg)
        .overflow_hidden()
        .child(
            v_flex()
                .id("question-scroll")
                .debug_selector(|| "question-scroll".into())
                .max_h(px(340.))
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&scroll)
                .px_3()
                .pt_2()
                .pb_2()
                .child(
                    v_flex()
                        .gap_2()
                        .flex_shrink_0()
                        .children(card.title.map(|title| {
                            h_flex()
                                .gap_2()
                                .children(card.actor.map(|actor| {
                                    Label::new(actor.to_owned())
                                        .text_xs()
                                        .text_color(palette.text_secondary)
                                }))
                                .child(
                                    Label::new(title.to_owned())
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM),
                                )
                        }))
                        .children(
                            card.message
                                .filter(|text| !text.trim().is_empty())
                                .map(|text| {
                                    Label::new(text.to_owned())
                                        .text_sm()
                                        .text_color(palette.text_secondary)
                                }),
                        )
                        .when(card.title.is_some() || card.message.is_some(), |title| {
                            title.mb_2()
                        }),
                )
                .children(questions),
        )
        .child(
            h_flex()
                .flex_shrink_0()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .border_t_1()
                .border_color(palette.hairline)
                .child(
                    Label::new(hint)
                        .min_w_0()
                        .text_xs()
                        .text_color(palette.text_secondary),
                )
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .gap_1()
                        .children(card.extra_actions)
                        .children(card.can_skip.then(|| {
                            let entity = entity.clone();
                            Button::new("question-dismiss")
                                .debug_selector(|| "question-dismiss".into())
                                .ghost()
                                .small()
                                .label("跳过")
                                .on_click(move |_, _, cx| {
                                    entity.update(cx, |_, cx| {
                                        cx.emit(UserQuestionResponse::Dismissed)
                                    });
                                })
                        }))
                        .children((total > 0).then(|| {
                            let entity = entity.clone();
                            Button::new("question-submit")
                                .debug_selector(|| "question-submit".into())
                                .primary()
                                .small()
                                .label("提交回答")
                                .disabled(!can_submit_all)
                                .on_click(move |_, _, cx| {
                                    entity.update(cx, |draft, cx| draft.submit(cx));
                                })
                        })),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::{QuestionSelection, UserQuestionAnswer};

    #[test]
    fn single_choice_requires_a_repeat_on_the_current_selection() {
        let mut draft = QuestionSelection::default();
        assert!(!draft.click_preset("甲", false, false));
        assert_eq!(draft.selected, ["甲"]);
        assert!(draft.click_preset("甲", false, true));
        assert!(!draft.click_preset("乙", false, true));
        assert_eq!(draft.selected, ["乙"]);
        assert!(draft.click_preset("乙", false, true));
    }

    #[test]
    fn repeat_requires_every_question_to_be_answered() {
        let mut first = QuestionSelection::default();
        let mut second = QuestionSelection::default();
        assert!(!first.click_preset("甲", false, false));
        assert!(!first.click_preset("甲", false, second.answered("")));
        assert_eq!(first.selected, ["甲"]);
        assert!(!second.click_preset("乙", false, false));
        assert!(first.click_preset("甲", false, second.answered("")));
    }

    #[test]
    fn multi_choice_only_toggles_and_custom_answers_preserve_the_selected_values() {
        let mut multi = QuestionSelection::default();
        assert!(!multi.click_preset("甲", true, false));
        assert!(!multi.click_preset("乙", true, true));
        assert!(!multi.click_preset("甲", true, true));
        multi.select_custom(true);
        assert!(multi.custom_selected);
        assert_eq!(
            multi.answer("multi", "补充"),
            UserQuestionAnswer {
                id: "multi".into(),
                selected: vec!["乙".into()],
                custom_text: Some("补充".into()),
            },
        );

        let mut single = QuestionSelection::default();
        single.click_preset("甲", false, false);
        single.select_custom(false);
        assert!(single.custom_selected);
        assert!(!single.answered(" \n "));
        assert!(single.answered(" 自定义 "));
        assert_eq!(
            single.answer("single", " 自定义 "),
            UserQuestionAnswer {
                id: "single".into(),
                selected: Vec::new(),
                custom_text: Some(" 自定义 ".into()),
            },
        );
    }
}
