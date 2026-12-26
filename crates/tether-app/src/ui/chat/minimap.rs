use std::rc::Rc;

use gpui_kit::{
    base::{h_flex, v_flex},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        Disableable,
    },
    prelude::FluentBuilder as _,
    *,
};

use super::{
    super::{motion, Palette, TetherWindow},
    timeline::{ChatViewport, TRACK_INSET, TRACK_WIDTH},
};

pub(in crate::ui) struct ChatMinimapEntry<'a> {
    pub id: &'a str,
    pub preview: &'a str,
    pub source: Option<&'a str>,
    pub accent: bool,
    pub loaded: bool,
    pub can_load: bool,
    pub substantial: bool,
}

pub(in crate::ui) type Jump = Rc<dyn Fn(usize, &str, bool, &mut App)>;

const RAIL_WIDTH: Pixels = px(20.);
const ROW: Pixels = px(24.);
const TOP: Pixels = px(20.);
pub(super) fn hot_width() -> Pixels {
    TRACK_INSET + TRACK_WIDTH + px(2.) + RAIL_WIDTH
}

pub(in crate::ui) struct Minimap {
    pub(super) trigger: Stateful<Div>,
    pub(super) preview: Option<Div>,
    #[cfg(target_os = "macos")]
    pub(super) preview_bounds: Option<Bounds<Pixels>>,
}

impl ChatViewport {
    pub(in crate::ui) fn rail<'a>(
        &self,
        scope: &str,
        entries: impl Iterator<Item = ChatMinimapEntry<'a>>,
        jump: Jump,
        inset: Pixels,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
    ) -> Minimap {
        let id = SharedString::from(format!("turn-minimap:{scope}"));
        let state = window.use_keyed_state(id.clone(), cx, |_, cx| {
            // 阅读位置可跨页缓存，指针捕获只属于当前挂载的时间线。
            self.reset_drag();
            (cx.focus_handle(), cx.focus_handle().tab_stop(true), false)
        });
        let (group, focus, hot) = state.read(cx).clone();
        let dragging = self.dragging();
        let expanded = !dragging && (hot || group.contains_focused(window, cx));
        let sample = motion::presence(
            (ElementId::from(id.clone()), "rail"),
            expanded,
            motion::HOVER,
            window,
            cx,
        );
        let mut trigger = div()
            .id(id.clone())
            .track_focus(&group)
            .tab_group()
            .absolute()
            .right(inset)
            .top_0()
            .bottom_0()
            .w(hot_width())
            .child(
                div()
                    .id("trigger")
                    .debug_selector(|| "turn-minimap-trigger".into())
                    .track_focus(&focus)
                    .role(Role::Button)
                    .aria_label("对话轮次跳转")
                    .aria_expanded(expanded)
                    .absolute()
                    .inset_0(),
            );
        let mut hot_zone = div().id("hot-zone").absolute().inset_0();
        let mut preview = None;
        #[cfg(target_os = "macos")]
        let mut preview_bounds = None;
        if !dragging && (expanded || sample.should_render()) {
            let active = self.active_index();
            let palette = Palette::current(cx);
            let bounds = self.timeline_scroll.bounds();
            let offset = self.rail_scroll.offset().y;
            let row_at = move |pos: Point<Pixels>| {
                let x = bounds.right() - inset - pos.x;
                let y = pos.y - bounds.top();
                (x >= hot_width() - RAIL_WIDTH
                    && x <= hot_width()
                    && y >= TOP
                    && y < bounds.size.height - TOP)
                    .then(|| ((y - TOP - offset) / ROW).floor() as usize)
            };
            let hovered = if hot {
                row_at(window.mouse_position())
            } else {
                None
            };
            let scroll = self.rail_scroll.clone();
            let mut rail = v_flex()
                .on_children_prepainted(move |_, window, _| {
                    if expanded && scroll.offset().y != offset {
                        window.request_animation_frame();
                    }
                })
                .id("markers")
                .absolute()
                .left_0()
                .top(TOP)
                .bottom(TOP)
                .w(RAIL_WIDTH)
                .opacity(sample.progress);
            if expanded {
                rail = rail
                    .debug_selector(|| "turn-minimap".into())
                    .role(Role::Navigation)
                    .aria_label("对话轮次跳转")
                    .overflow_y_scroll()
                    .track_scroll(&self.rail_scroll)
                    .occlude();
                hot_zone = hot_zone.on_mouse_move(move |event, window, _| {
                    if row_at(event.position) != hovered {
                        window.refresh();
                    }
                });
            } else {
                // 退出帧只绘制原位置的标记，不挂载按钮、遮挡层或滚轮监听。
                rail = rail.overflow_hidden();
            }
            let mut focused = None;
            let mut targets = Vec::new();
            for (index, item) in entries.enumerate() {
                let loaded = item.loaded;
                let enabled = loaded || item.can_load;
                let item_focus = expanded.then(|| {
                    window
                        .use_keyed_state(
                            SharedString::from(format!("{id}:focus:{}:{enabled}", item.id)),
                            cx,
                            |_, cx| cx.focus_handle().tab_stop(enabled),
                        )
                        .read(cx)
                        .clone()
                });
                let selected = item_focus.as_ref().is_some_and(|f| f.is_focused(window));
                if selected {
                    focused = Some(index);
                    if window.last_input_was_keyboard() {
                        self.rail_scroll.scroll_to_item(index);
                    }
                }
                let highlight =
                    expanded && (hovered == Some(index) || (hovered.is_none() && selected));
                let is_active = active == Some(index);
                let color = if highlight {
                    palette.accent
                } else if is_active {
                    if item.accent {
                        palette.bot_accent
                    } else {
                        palette.text_primary
                    }
                } else {
                    palette
                        .text_secondary
                        .opacity(if loaded { 0.36 } else { 0.20 })
                };
                let marker = div()
                    .rounded_full()
                    .bg(color)
                    .when(is_active && expanded, |m| {
                        m.debug_selector(|| "turn-minimap-active".into())
                    })
                    .when_else(
                        item.substantial,
                        |m| m.w(px(16.)).h(px(3.)),
                        |m| m.w(px(9.)).h(px(3.)),
                    );
                let Some(item_focus) = item_focus else {
                    rail = rail.child(
                        h_flex()
                            .flex_shrink_0()
                            .h(ROW)
                            .justify_center()
                            .top(offset)
                            .child(marker),
                    );
                    continue;
                };
                if enabled {
                    targets.push((index, item_focus.clone()));
                }
                let hint = if loaded {
                    ""
                } else if item.can_load {
                    "（点击加载并跳转）"
                } else {
                    "（尚未加载）"
                };
                let label = item.source.map_or_else(
                    || format!("第 {} 项 · {}{hint}", index + 1, item.preview),
                    |source| format!("第 {} 轮 · {source}：{}{hint}", index + 1, item.preview),
                );
                if highlight {
                    let width =
                        (bounds.size.width - inset - hot_width() - px(16.)).clamp(px(0.), px(300.));
                    let height = px(32.);
                    let y = (TOP + ROW * (index as f32 + 0.5) + offset - height / 2.)
                        .clamp(px(0.), (bounds.size.height - height).max(px(0.)));
                    let right = inset + hot_width() + px(8.);
                    #[cfg(target_os = "macos")]
                    {
                        preview_bounds = Some(Bounds::new(
                            point(bounds.right() - right - width, bounds.top() + y),
                            size(width, height),
                        ));
                    }
                    preview = Some(
                        h_flex()
                            .debug_selector(|| "turn-minimap-preview".into())
                            .absolute()
                            .right(right)
                            .top(y)
                            .max_w(width)
                            .h(height)
                            .px_3()
                            .rounded_full()
                            .border_1()
                            .border_color(palette.hairline)
                            .shadow_sm()
                            .bg(palette.surface_bg)
                            .text_color(palette.text_primary)
                            .text_sm()
                            .child(
                                Label::new(label.replace(['\r', '\n'], " "))
                                    .min_w_0()
                                    .truncate(),
                            ),
                    );
                }
                let turn_id = item.id.to_owned();
                let jump = jump.clone();
                rail = rail.child(
                    div().flex_shrink_0().h(ROW).child(
                        Button::new(("turn-minimap-item", index))
                            .debug_selector(|| format!("turn-minimap:{index}"))
                            .track_focus(&item_focus)
                            .ghost()
                            .disabled(!enabled)
                            .cursor_pointer()
                            .w(RAIL_WIDTH)
                            .h(ROW)
                            .p_0()
                            .accessibility_label(if is_active {
                                format!("{label}，当前轮次")
                            } else {
                                label
                            })
                            .child(marker)
                            .on_click(move |_, _, cx| jump(index, &turn_id, loaded, cx)),
                    ),
                );
            }
            trigger = trigger.child(rail).on_key_down(move |event, window, cx| {
                let target = match event.keystroke.key.as_str() {
                    "enter" | "space" if focused.is_none() => targets
                        .iter()
                        .find(|(i, _)| Some(*i) == active)
                        .or(targets.first()),
                    "down" => targets.iter().find(|(i, _)| focused.is_none_or(|n| *i > n)),
                    "up" => targets
                        .iter()
                        .rev()
                        .find(|(i, _)| focused.is_none_or(|n| *i < n)),
                    _ => return,
                };
                if let Some((_, handle)) = target {
                    handle.focus(window, cx);
                }
                cx.stop_propagation();
            });
        }
        // 最上层普通命中区跨过锚点的 BlockMouse，既不遮挡按钮也不拦截滑块。
        let trigger = trigger.child(
            hot_zone
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_hover(move |hover, _, cx| {
                    state.update(cx, |(_, _, hot), cx| {
                        *hot = *hover;
                        cx.notify();
                    })
                }),
        );
        Minimap {
            trigger,
            preview,
            #[cfg(target_os = "macos")]
            preview_bounds,
        }
    }
}
