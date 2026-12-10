use std::rc::Rc;

use gpui_kit::{
    base::{
        motion::{transition, Transition},
        v_flex, Placement,
    },
    component::{
        button::{Button, ButtonVariants},
        Disableable,
    },
    prelude::FluentBuilder as _,
    *,
};

use super::{
    super::{motion::HOVER, Palette, TetherWindow},
    timeline::ChatViewport,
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

impl ChatViewport {
    pub(in crate::ui) fn rail<'a>(
        &self,
        scope: &str,
        entries: impl Iterator<Item = ChatMinimapEntry<'a>>,
        jump: Jump,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
    ) -> Stateful<Div> {
        let active = self.active_index();
        let palette = Palette::current(cx);
        v_flex()
            .id(SharedString::from(format!("turn-minimap:{scope}")))
            .debug_selector(|| "turn-minimap".into())
            .role(Role::Navigation)
            .aria_label("对话轮次跳转")
            .absolute()
            .left(px(10.))
            .top(px(20.))
            .bottom(px(20.))
            .w(px(18.))
            .overflow_y_scroll()
            .track_scroll(&self.rail_scroll)
            .occlude()
            .children(entries.enumerate().map(|(index, item)| {
                let turn_id = item.id.to_owned();
                let loaded = item.loaded;
                let is_active = active == Some(index);
                let color = match (is_active, item.accent, loaded) {
                    (true, true, _) => palette.brain_accent,
                    (true, false, _) => palette.text_primary.opacity(0.88),
                    (false, _, true) => palette.text_secondary.opacity(0.36),
                    (false, _, false) => palette.text_secondary.opacity(0.20),
                };
                let key = ("turn-minimap-item", index);
                let (hovered, color) = window.with_element_namespace(
                    SharedString::from(format!("minimap:{scope}:{index}")),
                    |window| {
                        let hovered = window.use_keyed_state("hovered", cx, |_, _| false);
                        let color = if *hovered.read(cx) {
                            palette.accent
                        } else {
                            color
                        };
                        let color = transition("marker", color, Transition::new(HOVER), window, cx);
                        (hovered, color)
                    },
                );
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
                let jump = jump.clone();
                let button = Button::new(key)
                    .debug_selector(|| format!("turn-minimap:{index}"))
                    .ghost()
                    .disabled(!loaded && !item.can_load)
                    .cursor_pointer()
                    .w(px(18.))
                    .h(px(24.))
                    .p_0()
                    .tooltip_placement(Placement::Right)
                    .tooltip(label.clone())
                    .accessibility_label(if is_active {
                        format!("{label}，当前轮次")
                    } else {
                        label
                    })
                    .child(
                        div()
                            .rounded_full()
                            .bg(color)
                            .when(is_active, |marker| {
                                marker.debug_selector(|| "turn-minimap-active".into())
                            })
                            .when_else(
                                item.substantial,
                                |marker| marker.w(px(4.5)).h(px(15.)),
                                |marker| marker.size(px(6.)),
                            ),
                    )
                    .on_click(move |_, _, cx| jump(index, &turn_id, loaded, cx));
                div()
                    .id(("turn-minimap-hitbox", index))
                    .flex_shrink_0()
                    .on_hover(move |next, _, cx| {
                        hovered.update(cx, |current, cx| {
                            if current != next {
                                *current = *next;
                                cx.notify();
                            }
                        });
                    })
                    .child(button)
            }))
    }
}
