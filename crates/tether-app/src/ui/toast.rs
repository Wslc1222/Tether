use std::time::{Duration, Instant};

use gpui_kit::{
    base::{animation::ease_out_cubic, h_flex},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        ActiveTheme, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::icons::AppIcon;

use super::{
    palette::{Palette, RADIUS_CARD},
    TetherWindow,
};

const ENTER: Duration = Duration::from_millis(180);
const EXIT: Duration = Duration::from_millis(200);

#[derive(Clone, Copy)]
pub(super) enum ToastKind {
    Info,
    Success,
    Warning,
}

impl ToastKind {
    fn hold(self) -> Duration {
        Duration::from_millis(match self {
            Self::Info | Self::Success => 2500,
            Self::Warning => 5500,
        })
    }
}

pub(super) struct Toast {
    message: SharedString,
    kind: ToastKind,
    shown: Instant,
    closing: Option<Instant>,
}

impl Toast {
    fn sample(&self, now: Instant, reduced_motion: bool) -> (f32, Pixels, bool) {
        if reduced_motion {
            return (if self.closing.is_some() { 0. } else { 1. }, px(0.), false);
        }
        let enter = now.saturating_duration_since(self.shown).as_secs_f32() / ENTER.as_secs_f32();
        let entered = ease_out_cubic(enter);
        let exit = self.closing.map_or(0., |closing| {
            (now.saturating_duration_since(closing).as_secs_f32() / EXIT.as_secs_f32()).min(1.)
        });
        let motion = 6. * (1. - entered);
        (
            entered * (1. - exit),
            px(motion),
            enter < 1. || (self.closing.is_some() && exit < 1.),
        )
    }
}

impl TetherWindow {
    pub(super) fn clear_closing_toast_if_reduced(&mut self, cx: &App) {
        if cx.reduce_motion()
            && self
                .toast
                .as_ref()
                .is_some_and(|toast| toast.closing.is_some())
        {
            self.toast = None;
            self.toast_timer.take();
        }
    }

    pub(super) fn toast(
        &mut self,
        kind: ToastKind,
        message: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let enter = if cx.reduce_motion() {
            Duration::ZERO
        } else {
            ENTER
        };
        let timer = cx.background_executor().timer(enter + kind.hold());
        self.toast = Some(Toast {
            message: message.into(),
            kind,
            shown: cx.background_executor().now(),
            closing: None,
        });
        self.toast_timer = Some(cx.spawn(async move |view, cx| {
            timer.await;
            let _ = view.update(cx, |view, cx| view.close_toast(cx));
        }));
        cx.notify();
    }

    fn close_toast(&mut self, cx: &mut Context<Self>) {
        let Some(toast) = self.toast.as_mut().filter(|toast| toast.closing.is_none()) else {
            return;
        };
        if cx.reduce_motion() {
            self.toast = None;
            cx.notify();
            return;
        }
        toast.closing = Some(cx.background_executor().now());
        let timer = cx.background_executor().timer(EXIT);
        self.toast_timer = Some(cx.spawn(async move |view, cx| {
            timer.await;
            let _ = view.update(cx, |view, cx| {
                view.toast = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn toast_element(
        &self,
        compact: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Div> {
        // 弹窗打开时由窗口统一绘制提示，不在 WebView 顶栏重复显示。
        if compact && self.open_overlays.contains("plugin-modal") {
            return None;
        }
        let toast = self.toast.as_ref()?;
        let palette = Palette::current(cx);
        let (icon, color) = match toast.kind {
            ToastKind::Info => (AppIcon::Info, palette.accent),
            ToastKind::Success => (AppIcon::CircleCheck, palette.status_ok),
            ToastKind::Warning => (AppIcon::CircleAlert, cx.theme().warning),
        };
        let (opacity, offset, animating) =
            toast.sample(cx.background_executor().now(), cx.reduce_motion());
        if animating {
            window.request_animation_frame();
        }
        let button = Button::new("dismiss-toast")
            .ghost()
            .small()
            .w_full()
            .h_full()
            .px_3()
            .accessibility_label(format!("{}，关闭提示", toast.message))
            .tooltip(toast.message.clone())
            .on_click(cx.listener(|view, _, _, cx| view.close_toast(cx)))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(9.))
                    .child(Icon::new(icon).size(px(14.)).text_color(color))
                    .child(
                        Label::new(toast.message.clone())
                            .text_size(px(12.))
                            .text_color(palette.text_primary)
                            .min_w_0()
                            .truncate(),
                    ),
            );
        Some(
            div()
                .relative()
                .top(offset)
                .w(px(if compact { 184. } else { 220. }))
                .max_w_full()
                .h(px(if compact { 28. } else { 38. }))
                .flex_shrink_0()
                .rounded(RADIUS_CARD)
                .when(compact, |el| {
                    el.border_1().border_color(palette.control_border)
                })
                .bg(palette.surface_bg)
                .when(!compact, |el| el.shadow_md())
                .opacity(opacity)
                .child(button),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{px, size, TestAppContext};

    use super::{ToastKind, ENTER, EXIT};
    use crate::ui::{TetherWindow, View};

    #[gpui_kit::test]
    fn toast_replacement_cancels_previous_timeout_and_dismissal_fades(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let handle = cx.open_window(size(px(820.), px(540.)), |window, cx| {
            TetherWindow::loading(window, cx, View::Command, false)
        });
        handle
            .update(cx, |view, _, cx| {
                view.toast(ToastKind::Success, "已复制代码", cx)
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(ENTER + ToastKind::Success.hold());
        cx.run_until_parked();
        handle
            .update(cx, |view, _, cx| {
                assert!(view.toast.as_ref().unwrap().closing.is_some());
                view.toast(ToastKind::Warning, "打开失败", cx);
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(EXIT);
        cx.run_until_parked();
        handle
            .update(cx, |view, _, cx| {
                let toast = view.toast.as_ref().unwrap();
                assert_eq!(toast.message.as_str(), "打开失败");
                assert!(toast.closing.is_none());
                let (_, offset, _) = toast.sample(toast.shown, true);
                assert_eq!(offset, px(0.));
                view.close_toast(cx);
                assert!(view.toast.as_ref().unwrap().closing.is_some());
            })
            .unwrap();
        cx.run_until_parked();
        cx.executor().advance_clock(EXIT);
        cx.run_until_parked();
        handle
            .update(cx, |view, _, _| assert!(view.toast.is_none()))
            .unwrap();
    }
}
