use super::*;
use tether_plugins::TabStrip;

#[derive(Default)]
struct TabStripState {
    scroll: ScrollHandle,
    active_id: Option<String>,
    rename_candidate: Option<String>,
}

impl PluginRenderer<'_, '_> {
    pub(super) fn tab_strip(&mut self, strip: &TabStrip, path: SharedString) -> AnyElement {
        let palette = Palette::current(self.cx);
        let origin = self.slot.origin();
        let active = strip
            .items
            .iter()
            .position(|item| Some(&item.id) == strip.active_id.as_ref());
        let state = self.window.use_keyed_state(
            (ElementId::from("tab-strip"), path.clone()),
            self.cx,
            |_, _| TabStripState::default(),
        );
        // 仅在切换标签时跟随选中项，状态点或角标刷新时保留用户的滚动位置。
        let scroll = state.update(self.cx, |state, _| {
            if state.active_id != strip.active_id {
                if let Some(index) = active {
                    state.scroll.scroll_to_item(index);
                }
                state.active_id.clone_from(&strip.active_id);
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
        for (index, item) in strip.items.iter().enumerate() {
            let selected = active == Some(index);
            let tooltip = item.tooltip.as_ref().unwrap_or(&item.label).clone();
            let mut payload = item
                .payload
                .as_ref()
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            payload.insert("id".into(), json!(item.id));
            let payload = Value::Object(payload);
            let select = strip.select_action_id.clone();
            let rename = strip.rename_action_id.clone();
            let plugin = self.plugin.to_owned();
            let click_payload = payload.clone();
            let state = state.clone();
            let id = item.id.clone();
            let mut tab = h_flex()
                .id(SharedString::from(item.id.clone()))
                .debug_selector(|| format!("plugin-tab:{}", item.id))
                .group("plugin-strip-tab")
                .role(Role::Tab)
                .aria_label(item.label.clone())
                .cursor_pointer()
                .flex_shrink_0()
                .h(px(28.))
                .max_w(px(strip.tab_max_width.unwrap_or(200.)))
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
                .on_click(self.cx.listener(move |view, event: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    // 第一击可能已经触发切换并完成重绘，第二击不能仅凭当前激活状态判断。
                    let action = match event.click_count() {
                        1 => {
                            state.update(cx, |state, _| {
                                state.rename_candidate = selected.then(|| id.clone());
                            });
                            (!selected).then_some(&select)
                        }
                        2 if selected && state.read(cx).rename_candidate.as_ref() == Some(&id) => {
                            rename.as_ref()
                        }
                        _ => None,
                    };
                    if let Some(action) = action {
                        view.plugin_action(
                            &plugin,
                            action,
                            click_payload.clone(),
                            origin,
                            |_| {},
                            cx,
                        );
                    }
                }));
            if let Some(tint) = tone_color(item.dot_tone.as_deref(), self.cx) {
                let dot = div().size(px(6.)).flex_shrink_0().rounded_full().bg(tint);
                tab = tab.child(if item.dot_pulse == Some(true) {
                    motion::pulse(dot, self.cx)
                } else {
                    dot.into_any_element()
                });
            }
            if let Some(icon) = item.icon.as_deref().and_then(plugin_icon) {
                tab = tab.child(Icon::new(icon).size(px(13.)).flex_shrink_0());
            }
            tab = tab.child(
                v_flex()
                    .min_w_0()
                    .truncate()
                    .child(item.label.replace(['\n', '\r'], " ")),
            );
            if let Some(badge) = &item.badge {
                let color =
                    tone_color(item.badge_tone.as_deref(), self.cx).unwrap_or(palette.status_error);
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
                        .child(badge.clone()),
                );
            }
            if let Some(action) = strip
                .close_action_id
                .as_ref()
                .filter(|_| item.closable == Some(true))
            {
                let icon = item
                    .close_icon
                    .as_deref()
                    .and_then(plugin_icon)
                    .unwrap_or(AppIcon::Close);
                tab = tab.child(
                    self.tab_strip_button(
                        "close".into(),
                        icon,
                        item.close_tooltip.as_deref().unwrap_or("关闭"),
                        action,
                        payload,
                        true,
                    )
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
            .when(strip.grow.unwrap_or(true), |row| row.flex_1())
            .child(tabs);
        if let Some(action) = &strip.add_action_id {
            row = row.child(
                self.tab_strip_button(
                    (ElementId::from("add-tab"), path).into(),
                    AppIcon::Plus,
                    strip.add_tooltip.as_deref().unwrap_or("新建"),
                    action,
                    strip.add_payload.clone().unwrap_or(Value::Null),
                    false,
                )
                .debug_selector(|| "plugin-tab-strip:add".into()),
            );
        }
        row.into_any_element()
    }

    fn tab_strip_button(
        &self,
        id: ElementId,
        icon: AppIcon,
        tooltip: &str,
        action: &str,
        payload: Value,
        close: bool,
    ) -> Stateful<Div> {
        let palette = Palette::current(self.cx);
        let plugin = self.plugin.to_owned();
        let origin = self.slot.origin();
        let action = action.to_owned();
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
            .on_click(self.cx.listener(move |view, _, _, cx| {
                cx.stop_propagation();
                view.plugin_action(&plugin, &action, payload.clone(), origin, |_| {}, cx);
            }))
    }
}
