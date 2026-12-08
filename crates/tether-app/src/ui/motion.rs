use std::time::Duration;

use gpui_kit::{
    base::{
        h_flex,
        motion::{transition, Transition},
    },
    component::button::{Button, ButtonCustomVariant, ButtonVariants},
    *,
};

use super::palette::Palette;

pub(super) const HOVER: Duration = Duration::from_millis(120);

/// 由原生按钮处理键盘焦点、触发和无障碍语义。
pub(super) fn quiet_button(
    button: Button,
    key: impl Into<ElementId>,
    colors: (Hsla, Hsla),
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let key = key.into();
    let palette = Palette::current(cx);
    let hovered = window.use_keyed_state(key.clone(), cx, |_, _| false);
    let (background, foreground) =
        window.with_element_namespace(("hover-motion", hovered.entity_id()), |window| {
            let target = if *hovered.read(cx) {
                // blend 保留底色透明度，透明按钮直接使用悬停色。
                if colors.0.is_transparent() {
                    palette.hover()
                } else {
                    colors.0.blend(palette.hover())
                }
            } else {
                colors.0
            };
            let policy = Transition::new(HOVER);
            (
                transition("background", target, policy.clone(), window, cx),
                transition("foreground", colors.1, policy, window, cx),
            )
        });
    div()
        .id(key)
        .flex()
        .min_w_0()
        .on_hover(move |next, _, cx| {
            hovered.update(cx, |current, cx| {
                if *current != *next {
                    *current = *next;
                    cx.notify();
                }
            });
        })
        .child(
            button
                .custom(
                    ButtonCustomVariant::new(cx)
                        .foreground(foreground)
                        .hover(background)
                        .active(background.blend(palette.hover())),
                )
                .bg(background),
        )
}

pub(super) fn running_dot(color: Hsla, cx: &App) -> AnyElement {
    let dot = h_flex()
        .size(px(13.))
        .flex_shrink_0()
        .justify_center()
        .rounded_full()
        .bg(color.opacity(0.20))
        .child(super::status_dot(color));

    if cx.reduce_motion() {
        dot.into_any_element()
    } else {
        // GPUI 会把子 View 的帧失效向上传播到窗口根节点。保留同步时钟与原有渲染路径。
        dot.with_animation(
            "running-dot",
            Animation::new(Duration::from_millis(1800))
                .repeat_synced()
                .with_easing(|phase| 0.5 - 0.5 * (std::f32::consts::TAU * phase).cos()),
            |dot, progress| dot.opacity(0.45 + 0.55 * progress),
        )
        .into_any_element()
    }
}
