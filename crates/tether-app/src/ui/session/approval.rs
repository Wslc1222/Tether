use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        ActiveTheme, Icon, Sizable,
    },
    *,
};
use tether_core::{ApprovalDecision, PendingApproval};

use crate::icons::AppIcon;

use super::{Palette, TetherWindow, ToastKind, READING_WIDTH};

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
            let button = Button::new(("approval-option", index))
                .debug_selector(move || format!("approval-option:{index}"))
                .small()
                .label(option.label.clone());
            let button = if option.allow {
                button.outline()
            } else {
                button.ghost()
            };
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
        v_flex()
            .id(approval_id.clone())
            .debug_selector(|| "composer-approval".into())
            .w_full()
            .max_w(px(READING_WIDTH))
            .mx_auto()
            .mb_2()
            .flex_shrink_0()
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .border_1()
            .border_color(palette.control_border)
            .bg(palette.surface_bg)
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(
                        Icon::new(AppIcon::LockKeyhole)
                            .size(px(14.))
                            .text_color(palette.syntax_constant),
                    )
                    .child(Label::new(approval.title.clone()).font_semibold().text_sm()),
            )
            .children(approval.detail.as_ref().map(|detail| {
                div()
                    .id("approval-detail")
                    .debug_selector(|| "approval-detail".into())
                    .max_h(px(88.))
                    .overflow_y_scroll()
                    .rounded(px(5.))
                    .bg(palette.soft_bg)
                    .px_2()
                    .py_1()
                    .child(
                        Label::new(detail.clone())
                            .font_family(cx.theme().mono_font_family.clone())
                            .whitespace_normal()
                            .text_xs()
                            .text_color(palette.text_body),
                    )
            }))
            .child(h_flex().flex_wrap().justify_end().gap_1().children(buttons))
    }
}
