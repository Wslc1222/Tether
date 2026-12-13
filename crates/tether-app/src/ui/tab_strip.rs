use std::rc::Rc;

use super::{
    motion,
    palette::{Palette, RADIUS_MICRO},
    TetherWindow,
};
use crate::icons::AppIcon;
use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{tooltip::Tooltip, Icon},
    prelude::FluentBuilder as _,
    *,
};

pub(super) struct Tab<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub tooltip: String,
    pub icon: Option<AppIcon>,
    pub dot: Option<(Hsla, bool)>,
    pub badge: Option<(&'a str, Hsla)>,
    pub close: Option<(AppIcon, &'a str)>,
}

pub(super) struct TabStrip<'a> {
    pub items: Vec<Tab<'a>>,
    pub active_id: Option<&'a str>,
    pub add_tooltip: Option<&'a str>,
    pub grow: bool,
    pub max_width: f32,
}

pub(super) enum TabAction<'a> {
    Select(&'a str),
    Rename(&'a str),
    Close(&'a str),
    Add,
}

#[derive(Default)]
struct TabStripState {
    scroll: ScrollHandle,
    active_id: Option<String>,
    rename_candidate: Option<String>,
}

impl TabStrip<'_> {
    pub(super) fn render(
        self,
        path: SharedString,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
        dispatch: impl Fn(&mut TetherWindow, TabAction, &mut Window, &mut Context<TetherWindow>)
            + 'static,
    ) -> AnyElement {
        let palette = Palette::current(cx);
        let dispatch = Rc::new(dispatch);
        let active = self
            .items
            .iter()
            .position(|item| Some(item.id) == self.active_id);
        let state =
            window.use_keyed_state((ElementId::from("tab-strip"), path.clone()), cx, |_, _| {
                TabStripState::default()
            });
        // 仅在切换标签时跟随选中项，状态点或角标刷新时保留用户的滚动位置。
        let scroll = state.update(cx, |state, _| {
            if state.active_id.as_deref() != self.active_id {
                if let Some(index) = active {
                    state.scroll.scroll_to_item(index);
                    // GPUI 在写入本帧视口尺寸之前定位标签。徽标改变宽度时用新视口再定位一次。
                    let scroll = state.scroll.clone();
                    let width = scroll.bounds().size.width;
                    window.on_next_frame(move |window, _| {
                        if scroll.bounds().size.width != width {
                            scroll.scroll_to_item(index);
                            window.refresh();
                        }
                    });
                }
                state.active_id = self.active_id.map(str::to_owned);
            }
            state.scroll.clone()
        });

        let mut tabs = h_flex()
            .id(path.clone())
            .debug_selector(|| "plugin-tab-strip:viewport".into())
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .gap(px(3.));
        for (index, item) in self.items.into_iter().enumerate() {
            let selected = active == Some(index);
            let tooltip = item.tooltip;
            let on_click = dispatch.clone();
            let state = state.clone();
            let id = item.id.to_owned();
            let mut tab = h_flex()
                .id(SharedString::from(id.clone()))
                .debug_selector(|| format!("plugin-tab:{}", item.id))
                .group("plugin-strip-tab")
                .role(Role::Tab)
                .aria_label(item.label.to_owned())
                .cursor_pointer()
                .flex_shrink_0()
                .h(px(28.))
                .max_w(px(self.max_width))
                .pl(px(9.))
                .pr(px(6.))
                .gap(px(5.))
                .rounded(px(7.))
                .border_1()
                .border_color(transparent_black())
                .text_size(px(13.))
                .text_color(palette.text_secondary)
                .when_else(
                    selected,
                    |tab| {
                        tab.bg(palette.soft_bg)
                            .border_color(palette.hairline.opacity(0.7))
                            .text_color(palette.text_primary)
                            .font_medium()
                    },
                    |tab| tab.hover(|s| s.bg(palette.hover()).text_color(palette.text_primary)),
                )
                .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    // 第一击可能已经触发切换并完成重绘，第二击不能仅凭当前激活状态判断。
                    let action = match event.click_count() {
                        1 => {
                            state.update(cx, |state, _| {
                                state.rename_candidate = selected.then(|| id.clone());
                            });
                            (!selected).then_some(TabAction::Select(&id))
                        }
                        2 if selected && state.read(cx).rename_candidate.as_ref() == Some(&id) => {
                            Some(TabAction::Rename(&id))
                        }
                        _ => None,
                    };
                    if let Some(action) = action {
                        on_click(view, action, window, cx);
                    }
                }));
            if let Some((tint, pulse)) = item.dot {
                let dot = div().size(px(6.)).flex_shrink_0().rounded_full().bg(tint);
                tab = tab.child(if pulse {
                    motion::pulse(dot, cx)
                } else {
                    dot.into_any_element()
                });
            }
            if let Some(icon) = item.icon {
                tab = tab.child(Icon::new(icon).size(px(13.)).flex_shrink_0());
            }
            tab = tab.child(
                v_flex()
                    .min_w_0()
                    .truncate()
                    .child(item.label.replace(['\n', '\r'], " ")),
            );
            if let Some((badge, color)) = item.badge {
                tab = tab.child(
                    div()
                        .rounded_full()
                        .px(px(4.))
                        .min_w_0()
                        .max_w(px(42.))
                        .truncate()
                        .text_size(px(10.))
                        .line_height(px(15.))
                        .font_medium()
                        .bg(color.opacity(0.14))
                        .text_color(color)
                        .child(badge.to_owned()),
                );
            }
            if let Some((icon, tip)) = item.close {
                let on_close = dispatch.clone();
                let id = item.id.to_owned();
                tab = tab.child(
                    Self::button("close".into(), icon, tip, true, cx)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            cx.stop_propagation();
                            on_close(view, TabAction::Close(&id), window, cx);
                        }))
                        .debug_selector(|| format!("plugin-tab-close:{}", item.id))
                        .when(!selected, |el| {
                            el.invisible()
                                .group_hover("plugin-strip-tab", |s| s.visible())
                        }),
                );
            }
            // 每个滚动子节点对应一个标签，分隔线不会改变 scroll_to_item 的索引。
            let separate = index > 0 && !selected && active != Some(index - 1);
            tabs = tabs.child(
                h_flex()
                    .flex_shrink_0()
                    .gap(px(3.))
                    .when(separate, |row| {
                        row.child(div().w(px(1.)).h(px(13.)).bg(palette.hairline))
                    })
                    .child(tab),
            );
        }
        // 只有外层占满剩余宽度。内层按内容收缩，空白区不绑定点击或滚动事件。
        let mut row = h_flex()
            .min_w_0()
            .h(px(28.))
            .gap(px(4.))
            .when(self.grow, |row| row.flex_1())
            .child(tabs);
        if let Some(tooltip) = self.add_tooltip {
            row = row.child(
                Self::button(
                    (ElementId::from("add-tab"), path).into(),
                    AppIcon::Plus,
                    tooltip,
                    false,
                    cx,
                )
                .debug_selector(|| "plugin-tab-strip:add".into())
                .on_click(cx.listener(move |view, _, window, cx| {
                    cx.stop_propagation();
                    dispatch(view, TabAction::Add, window, cx);
                })),
            );
        }
        row.into_any_element()
    }

    fn button(id: ElementId, icon: AppIcon, tooltip: &str, close: bool, cx: &App) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let tooltip = tooltip.to_owned();
        h_flex()
            .id(id)
            .role(Role::Button)
            .aria_label(tooltip.clone())
            .size(px(if close { 17. } else { 25. }))
            .justify_center()
            .flex_shrink_0()
            .cursor_pointer()
            .rounded(RADIUS_MICRO)
            .text_color(palette.text_secondary)
            .hover(|s| s.bg(palette.hover()).text_color(palette.text_primary))
            .child(Icon::new(icon).size(px(if close { 12. } else { 15. })))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    }
}
