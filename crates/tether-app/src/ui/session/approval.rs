use gpui_kit::*;
use tether_core::{ApprovalDecision, PendingApproval};

use super::{composer, Palette, TetherWindow, ToastKind};

impl TetherWindow {
    pub(super) fn approval_card(
        &self,
        approval: &PendingApproval,
        palette: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let (session_id, approval_id) = (
            SharedString::from(approval.session_id.clone()),
            SharedString::from(approval.approval_id.clone()),
        );
        let buttons = approval.options.iter().enumerate().map(|(index, option)| {
            let button = composer::approval_option(index, option.label.clone(), option.allow);
            let (session_id, approval_id, option_id) =
                (session_id.clone(), approval_id.clone(), option.id.clone());
            button.on_click(cx.listener(move |view, _, window, cx| {
                let Some(runtime) = &view.runtime else {
                    return;
                };
                match runtime.respond_approval(
                    session_id.as_str(),
                    approval_id.as_str(),
                    ApprovalDecision::Selected(option_id.clone()),
                ) {
                    Ok(()) => view.focus_composer(window, cx),
                    Err(error) => {
                        view.toast(ToastKind::Warning, format!("无法提交确认：{error}"), cx)
                    }
                }
            }))
        });
        composer::approval_card(
            approval_id.clone(),
            &approval.title,
            None,
            approval.detail.as_deref(),
            buttons.map(IntoElement::into_any_element),
            palette,
            cx,
        )
    }
}
