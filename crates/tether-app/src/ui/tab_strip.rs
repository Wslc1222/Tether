use std::rc::Rc;

use super::{
    motion,
    palette::{Elevation, Palette, RADIUS_MICRO},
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
    pub reorder_from: Option<usize>,
}

pub(super) enum TabAction<'a> {
    Select(&'a str),
    Rename(&'a str),
    Close(&'a str),
    Add,
    Reorder { from: &'a str, to: &'a str },
}

struct TabDrag {
    strip: SharedString,
    id: String,
    label: SharedString,
}

struct DragPreview(SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::current(cx);
        div()
            .max_w(px(210.))
            .truncate()
            .px_3()
            .py_1()
            .rounded(px(8.))
            .bg(p.surface_bg)
            .border_1()
            .border_color(p.island_border)
            .shadow(Elevation::Raised.shadows(p.is_dark))
            .text_sm()
            .text_color(p.text_primary)
            .child(self.0.clone())
    }
}

pub(super) fn reorder<T>(items: &mut [T], from: &str, to: &str, key: impl Fn(&T) -> &str) {
    let Some(a) = items.iter().position(|v| key(v) == from) else {
        return;
    };
    let Some(b) = items.iter().position(|v| key(v) == to) else {
        return;
    };
    if a < b {
        items[a..=b].rotate_left(1);
    } else if a > b {
        items[b..=a].rotate_right(1);
    }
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

        // 让 flex 布局从实际分配宽度扣掉添加按钮和间距。相同基准、收缩率和下限保证等宽。
        let max = self.max_width.clamp(84., 210.);
        let n = self.items.len() as f32;
        let ideal = max * n + 3. * (n - 1.).max(0.);
        let drag_scroll = scroll.clone();
        let strip = path.clone();
        let mut tabs = h_flex()
            .id(path.clone())
            .debug_selector(|| "plugin-tab-strip:viewport".into())
            .min_w_0()
            .w_full()
            .h(px(38.))
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .on_scroll(|_, window, _| window.refresh())
            .on_drag_move(move |event: &DragMoveEvent<TabDrag>, window, cx| {
                if event.drag(cx).strip != strip || !event.bounds.contains(&event.event.position) {
                    return;
                }
                let x = event.event.position.x;
                let delta = if x < event.bounds.left() + px(25.) {
                    18.
                } else if x > event.bounds.right() - px(25.) {
                    -18.
                } else {
                    return;
                };
                let mut offset = drag_scroll.offset();
                offset.x = (offset.x + px(delta)).clamp(-drag_scroll.max_offset().x, px(0.));
                drag_scroll.set_offset(offset);
                window.refresh();
            })
            .gap(px(3.));
        for (index, item) in self.items.into_iter().enumerate() {
            let selected = active == Some(index);
            let tooltip = item.tooltip;
            let on_click = dispatch.clone();
            let drag_state = state.clone();
            let state = state.clone();
            let id = item.id.to_owned();
            let mut tab = h_flex()
                .id(SharedString::from(id.clone()))
                .debug_selector(|| format!("plugin-tab:{}", item.id))
                .group("plugin-strip-tab")
                .role(Role::Tab)
                .aria_label(item.label.to_owned())
                .cursor_pointer()
                .w(px(max))
                .min_w(px(84.))
                .h(px(28.))
                .pl(px(9.))
                .pr(px(6.))
                .gap(px(5.))
                .rounded(px(9.))
                .border_1()
                .border_color(transparent_black())
                .text_size(px(13.))
                .text_color(palette.text_secondary)
                .when_else(
                    selected,
                    |tab| {
                        tab.bg(palette.surface_bg)
                            .border_color(palette.island_border)
                            .shadow(Elevation::Card.shadows(palette.is_dark))
                            .text_color(palette.text_primary)
                            .font_medium()
                    },
                    |tab| {
                        tab.hover(|s| {
                            s.bg(palette.island_bg.blend(palette.hover()))
                                .shadow(Elevation::Card.shadows(palette.is_dark))
                                .text_color(palette.text_primary)
                        })
                    },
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
            if self.reorder_from.is_some_and(|first| index >= first) {
                let target = item.id.to_owned();
                let origin = path.clone();
                let callback = dispatch.clone();
                tab = tab
                    .on_drag(
                        TabDrag {
                            strip: path.clone(),
                            id: target.clone(),
                            label: item.label.to_owned().into(),
                        },
                        move |drag, _, _, cx| {
                            drag_state.update(cx, |state, _| state.rename_candidate = None);
                            cx.new(|_| DragPreview(drag.label.clone()))
                        },
                    )
                    .drag_over::<TabDrag>(move |style, _, _, _| style.border_color(palette.accent))
                    .on_drop(cx.listener(move |view, drag: &TabDrag, window, cx| {
                        if drag.strip == origin && drag.id != target {
                            callback(
                                view,
                                TabAction::Reorder {
                                    from: &drag.id,
                                    to: &target,
                                },
                                window,
                                cx,
                            );
                        }
                    }));
            }
            if let Some((tint, pulse)) = item.dot {
                let dot = move || div().size(px(6.)).flex_shrink_0().rounded_full().bg(tint);
                tab = tab.child(if pulse {
                    motion::pulse("tab-dot", dot, cx)
                } else {
                    dot().into_any_element()
                });
            }
            if let Some(icon) = item.icon {
                tab = tab.child(Icon::new(icon).size(px(13.)).flex_shrink_0());
            }
            tab = tab.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(item.label.replace(['\n', '\r'], " ")),
            );
            if let Some(("", color)) = item.badge {
                tab = tab.child(div().size(px(7.)).flex_shrink_0().rounded_full().bg(color));
            } else if let Some((badge, color)) = item.badge {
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
            tabs = tabs.child(tab);
        }
        let viewport = div().relative().min_w_0().w(px(ideal)).child(tabs).child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    if scroll.max_offset().x + scroll.offset().x > px(1.) {
                        let fade = Bounds::new(
                            point(bounds.right() - px(18.), bounds.top()),
                            size(px(18.), bounds.size.height),
                        );
                        window.paint_quad(fill(
                            fade,
                            linear_gradient(
                                90.,
                                linear_color_stop(palette.island_bg.opacity(0.), 0.),
                                linear_color_stop(palette.island_bg, 1.),
                            ),
                        ));
                    }
                },
            )
            .absolute()
            .inset_0(),
        );
        let mut row = h_flex()
            .min_w_0()
            .h(px(38.))
            .gap(px(4.))
            .when(self.grow, |row| row.flex_1())
            .child(viewport);
        if let Some(tooltip) = self.add_tooltip {
            let add = if path.as_ref() == "session-tabs" {
                "command-tab-add"
            } else {
                "plugin-tab-strip:add"
            };
            row = row.child(
                Self::button(
                    (ElementId::from("add-tab"), path).into(),
                    AppIcon::Plus,
                    tooltip,
                    false,
                    cx,
                )
                .debug_selector(move || add.into())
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
