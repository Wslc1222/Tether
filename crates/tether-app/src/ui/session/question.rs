use gpui_kit::*;
use tether_core::{PendingUserQuestion, UserQuestionResponse};

use super::{
    composer::{self, QuestionCard, QuestionDraft},
    Palette, TetherWindow, ToastKind,
};

#[cfg(test)]
mod tests;

pub(in crate::ui) struct SessionQuestionDraft {
    pub(in crate::ui) question_id: String,
    draft: Entity<QuestionDraft>,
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
        let session_id = question.session_id.clone();
        let question_id = question.question_id.clone();
        let draft = cx.new(|cx| QuestionDraft::new(&question.questions, window, cx));
        cx.observe(&draft, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&draft, window, {
            let (session_id, question_id) = (session_id.clone(), question_id.clone());
            move |view, _, response, _, cx| {
                if view.composer_id() == Some(session_id.as_str()) {
                    view.answer_question(&session_id, &question_id, response.clone(), cx);
                }
            }
        })
        .detach();
        self.question_drafts
            .insert(session_id, SessionQuestionDraft { question_id, draft });
    }

    pub(super) fn question_card(
        &self,
        question: &PendingUserQuestion,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let session_card_id = ElementId::from((
            ElementId::from("composer-question"),
            SharedString::from(question.session_id.clone()),
        ));
        composer::question_card(
            &self.question_drafts[&question.session_id].draft,
            QuestionCard {
                id: ElementId::from((
                    session_card_id,
                    SharedString::from(question.question_id.clone()),
                )),
                title: None,
                actor: None,
                message: question.message.as_deref(),
                can_skip: true,
                extra_actions: Vec::new(),
            },
            palette,
            cx,
        )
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
