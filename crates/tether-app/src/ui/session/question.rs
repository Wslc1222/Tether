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
use tether_core::{PendingUserQuestion, UserQuestionAnswer, UserQuestionResponse};

use crate::icons::AppIcon;

use super::{Palette, TetherWindow, ToastKind, READING_WIDTH};

#[cfg(test)]
mod tests;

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

struct QuestionDraft {
    selection: QuestionSelection,
    custom_input: Entity<InputState>,
}

pub(in crate::ui) struct SessionQuestionDraft {
    pub(in crate::ui) question_id: String,
    questions: Vec<QuestionDraft>,
}

impl SessionQuestionDraft {
    fn answered_count(&self, cx: &App) -> usize {
        self.questions
            .iter()
            .filter(|draft| {
                draft
                    .selection
                    .answered(&draft.custom_input.read(cx).value())
            })
            .count()
    }
}

impl TetherWindow {
    pub(super) fn prepare_question_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(question) = self
            .state
            .active()
            .and_then(|row| row.pending_question.as_ref())
        else {
            return;
        };
        if self
            .question_drafts
            .get(&question.session_id)
            .is_some_and(|draft| draft.question_id == question.question_id)
        {
            return;
        }
        let questions = question
            .questions
            .iter()
            .enumerate()
            .map(|(index, q)| {
                let custom_input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("输入补充内容…")
                        .masked(q.secret)
                });
                let session_id = question.session_id.clone();
                let question_id = question.question_id.clone();
                let multi_select = q.multi_select;
                cx.subscribe_in(&custom_input, window, move |view, input, event, _, cx| {
                    let Some(draft) = view
                        .question_drafts
                        .get_mut(&session_id)
                        .filter(|draft| draft.question_id == question_id)
                    else {
                        return;
                    };
                    match event {
                        InputEvent::Change => {
                            if !input.read(cx).value().trim().is_empty() {
                                draft.questions[index].selection.select_custom(multi_select);
                            }
                            cx.notify();
                        }
                        InputEvent::PressEnter {
                            secondary: false,
                            shift: false,
                        } if view.composer_id() == Some(session_id.as_str()) => {
                            view.submit_question(&session_id, &question_id, cx);
                        }
                        _ => {}
                    }
                })
                .detach();
                QuestionDraft {
                    selection: QuestionSelection::default(),
                    custom_input,
                }
            })
            .collect();
        self.question_drafts.insert(
            question.session_id.clone(),
            SessionQuestionDraft {
                question_id: question.question_id.clone(),
                questions,
            },
        );
    }

    pub(super) fn question_card(
        &self,
        question: &PendingUserQuestion,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let draft = &self.question_drafts[&question.session_id];
        let answered = draft.answered_count(cx);
        let total = question.questions.len();
        let can_submit_all = answered == total;
        let session_id = SharedString::from(question.session_id.clone());
        let question_id = SharedString::from(question.question_id.clone());
        let hint = if total == 1 && !question.questions[0].multi_select {
            "单击选中，再点已选项或点击「提交回答」".into()
        } else {
            format!("已回答 {answered}/{total} 题")
        };
        let questions = question
            .questions
            .iter()
            .zip(&draft.questions)
            .enumerate()
            .map(|(index, (q, draft))| {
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
                            palette.control_border
                        })
                        .rounded(if multi_select { px(3.) } else { px(7.) })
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
                    let (session_id, question_id) = (session_id.clone(), question_id.clone());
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
                        .on_click(cx.listener(move |view, _, window, cx| {
                            let Some(draft) = view
                                .question_drafts
                                .get_mut(session_id.as_str())
                                .filter(|draft| draft.question_id == question_id.as_str())
                            else {
                                return;
                            };
                            let can_submit_all = draft.answered_count(cx) == draft.questions.len();
                            let draft = &mut draft.questions[index];
                            if let Some(value) = &value {
                                if draft
                                    .selection
                                    .click_preset(value, multi_select, can_submit_all)
                                {
                                    view.submit_question(&session_id, &question_id, cx);
                                    return;
                                }
                                if !multi_select && !draft.custom_input.read(cx).value().is_empty()
                                {
                                    draft
                                        .custom_input
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                }
                            } else {
                                draft.selection.select_custom(multi_select);
                                draft
                                    .custom_input
                                    .update(cx, |input, cx| input.focus(window, cx));
                            }
                            cx.notify();
                        }))
                });
                v_flex()
                    .id(("question", index))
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
                    .children(options)
                    .when(draft.selection.custom_selected, |question| {
                        question.child(
                            div()
                                .debug_selector(move || format!("question-input:{index}"))
                                .w_full()
                                .child(
                                    Input::new(&draft.custom_input)
                                        .w_full()
                                        .aria_label("输入补充内容"),
                                ),
                        )
                    })
            });
        let session_card_id =
            ElementId::from((ElementId::from("composer-question"), session_id.clone()));
        v_flex()
            .id((session_card_id, question_id.clone()))
            .debug_selector(|| "composer-question".into())
            .w_full()
            .max_w(px(READING_WIDTH))
            .min_h_0()
            .mx_auto()
            .mb_2()
            .rounded(px(13.))
            .border_1()
            .border_color(palette.accent.opacity(0.28))
            .bg(palette.surface_bg)
            .overflow_hidden()
            .child(
                div()
                    .id("question-scroll")
                    .debug_selector(|| "question-scroll".into())
                    .max_h(px(340.))
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_3()
                    .py_2()
                    .child(
                        v_flex()
                            .gap_3()
                            .children(
                                question
                                    .message
                                    .as_ref()
                                    .filter(|text| !text.trim().is_empty())
                                    .map(|text| {
                                        Label::new(text.clone())
                                            .text_sm()
                                            .text_color(palette.text_secondary)
                                    }),
                            )
                            .children(questions),
                    ),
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
                            .child(
                                Button::new("question-dismiss")
                                    .debug_selector(|| "question-dismiss".into())
                                    .ghost()
                                    .small()
                                    .label("跳过")
                                    .on_click(cx.listener({
                                        let (session_id, question_id) =
                                            (session_id.clone(), question_id.clone());
                                        move |view, _, _, cx| {
                                            view.answer_question(
                                                &session_id,
                                                &question_id,
                                                UserQuestionResponse::Dismissed,
                                                cx,
                                            );
                                        }
                                    })),
                            )
                            .child(
                                Button::new("question-submit")
                                    .debug_selector(|| "question-submit".into())
                                    .primary()
                                    .small()
                                    .label("提交回答")
                                    .disabled(!can_submit_all)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.submit_question(&session_id, &question_id, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn submit_question(&mut self, session_id: &str, question_id: &str, cx: &mut Context<Self>) {
        let Some(question) = self
            .state
            .active()
            .and_then(|row| row.pending_question.as_ref())
            .filter(|question| {
                question.session_id == session_id && question.question_id == question_id
            })
        else {
            return;
        };
        let draft = &self.question_drafts[session_id];
        if draft.answered_count(cx) != question.questions.len() {
            return;
        }
        let answers = question
            .questions
            .iter()
            .zip(&draft.questions)
            .map(|(q, draft)| {
                draft
                    .selection
                    .answer(&q.id, &draft.custom_input.read(cx).value())
            })
            .collect();
        self.answer_question(
            session_id,
            question_id,
            UserQuestionResponse::Submitted(answers),
            cx,
        );
    }

    fn answer_question(
        &mut self,
        session_id: &str,
        question_id: &str,
        response: UserQuestionResponse,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        let action = match &response {
            UserQuestionResponse::Dismissed => "跳过问题",
            UserQuestionResponse::Submitted(_) => "提交回答",
        };
        match runtime.answer_question(session_id, question_id, response) {
            Ok(()) => {
                self.question_drafts.remove(session_id);
                if let Some(row) = self
                    .state
                    .sessions
                    .iter_mut()
                    .find(|row| row.session.id == session_id)
                {
                    row.pending_question = None;
                }
                cx.notify();
            }
            Err(error) => self.toast(ToastKind::Warning, format!("{action}失败：{error}"), cx),
        }
    }
}
