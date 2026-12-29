use super::*;
use crate::ui::tab_strip::{Tab, TabAction, TabStrip};

impl PluginRenderer<'_, '_> {
    pub(super) fn tab_strip(
        &mut self,
        strip: &tether_plugins::TabStrip,
        path: SharedString,
    ) -> AnyElement {
        let palette = Palette::current(self.cx);
        let items = strip
            .items
            .iter()
            .map(|item| Tab {
                id: &item.id,
                label: &item.label,
                tooltip: item.tooltip.as_ref().unwrap_or(&item.label).clone(),
                icon: item.icon.as_deref().and_then(plugin_icon),
                dot: tone_color(item.dot_tone.as_deref(), self.cx)
                    .map(|color| (color, item.dot_pulse == Some(true))),
                badge: item.badge.as_deref().map(|text| {
                    (
                        text,
                        tone_color(item.badge_tone.as_deref(), self.cx)
                            .unwrap_or(palette.status_error),
                    )
                }),
                close: (item.closable == Some(true) && strip.close_action_id.is_some()).then(
                    || {
                        (
                            item.close_icon
                                .as_deref()
                                .and_then(plugin_icon)
                                .unwrap_or(AppIcon::Close),
                            item.close_tooltip.as_deref().unwrap_or("关闭"),
                        )
                    },
                ),
            })
            .collect();
        let tabs = TabStrip {
            items,
            active_id: strip.active_id.as_deref(),
            add_tooltip: strip
                .add_action_id
                .as_ref()
                .map(|_| strip.add_tooltip.as_deref().unwrap_or("新建")),
            grow: strip.grow.unwrap_or(true),
            max_width: strip.tab_max_width.unwrap_or(210.),
            reorder_from: strip.reorder_action_id.as_ref().map(|_| 0),
        };
        let origin = self.slot.origin();
        let plugin = self.plugin.to_owned();
        let actions = strip.clone();
        render_with_aux(
            tabs,
            self.header_tabs.take(),
            path,
            self.window,
            self.cx,
            move |view, event, _, cx| {
                let (action, id) = match event {
                    TabAction::Select(id) => (Some(&actions.select_action_id), Some(id)),
                    TabAction::Rename(id) => (actions.rename_action_id.as_ref(), Some(id)),
                    TabAction::Close(id) => (actions.close_action_id.as_ref(), Some(id)),
                    TabAction::Reorder { from, to } => {
                        if let Some(action) = &actions.reorder_action_id {
                            let mut ids = actions
                                .items
                                .iter()
                                .map(|item| item.id.clone())
                                .collect::<Vec<_>>();
                            crate::ui::tab_strip::reorder(&mut ids, from, to, String::as_str);
                            view.plugin_action(
                                &plugin,
                                action,
                                json!({"id":from,"target_id":to,"ids":ids}),
                                origin,
                                |_| {},
                                cx,
                            );
                        }
                        return;
                    }
                    TabAction::Add => (actions.add_action_id.as_ref(), None),
                };
                let Some(action) = action else { return };
                let payload = if let Some(id) = id {
                    let mut fields = actions
                        .items
                        .iter()
                        .find(|item| item.id == id)
                        .and_then(|item| item.payload.as_ref())
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    fields.insert("id".into(), json!(id));
                    Value::Object(fields)
                } else {
                    actions.add_payload.clone().unwrap_or(Value::Null)
                };
                view.plugin_action(&plugin, action, payload, origin, |_| {}, cx);
            },
        )
    }
}

// 两组标签共享滚动和布局。宿主 id 与插件实际 id 不相交，跨组拖动直接忽略。
pub(super) fn render_with_aux(
    mut strip: TabStrip<'_>,
    aux: Option<&ViewTabs>,
    path: SharedString,
    window: &mut Window,
    cx: &mut Context<TetherWindow>,
    dispatch: impl Fn(&mut TetherWindow, TabAction, &mut Window, &mut Context<TetherWindow>) + 'static,
) -> AnyElement {
    let Some(aux) = aux else {
        return strip.render(path, window, cx, dispatch);
    };
    let mut prefix = String::from("aux:");
    while strip.items.iter().any(|item| item.id.starts_with(&prefix)) {
        prefix.push(':');
    }
    let ids = aux
        .items
        .iter()
        .map(|item| format!("{prefix}{}", item.plugin_id))
        .collect::<Vec<_>>();
    let palette = Palette::current(cx);
    let mut items = strip.items;
    let mut active_id = strip.active_id;
    strip.reorder_from.get_or_insert(items.len());
    for (item, id) in aux.items.iter().zip(&ids) {
        if aux.active.as_ref() == Some(&item.plugin_id) {
            active_id = Some(id);
        }
        items.push(Tab {
            id,
            label: &item.title,
            tooltip: item.title.clone(),
            icon: Some(item.icon.unwrap_or(AppIcon::Blocks)),
            dot: None,
            badge: item.badge.as_deref().map(|text| {
                (
                    text,
                    tone_color(item.badge_tone.as_deref(), cx).unwrap_or(palette.status_error),
                )
            }),
            close: Some((AppIcon::Close, "关闭标签页")),
        });
    }
    TabStrip {
        items,
        active_id,
        ..strip
    }
    .render(
        path,
        window,
        cx,
        move |view, event, window, cx| match event {
            TabAction::Select(id) if id.starts_with(&prefix) => {
                view.activate_command_tab(id.strip_prefix(&prefix), window, cx)
            }
            TabAction::Close(id) if id.starts_with(&prefix) => {
                view.close_command_tab(&id[prefix.len()..], window, cx)
            }
            TabAction::Rename(id) if id.starts_with(&prefix) => {}
            TabAction::Reorder { from, to }
                if from.starts_with(&prefix) || to.starts_with(&prefix) =>
            {
                if let (Some(from), Some(to)) =
                    (from.strip_prefix(&prefix), to.strip_prefix(&prefix))
                {
                    crate::ui::tab_strip::reorder(
                        &mut view.plugins.tabs_mut(&view.view).items,
                        from,
                        to,
                        |tab| &tab.plugin_id,
                    );
                    cx.notify();
                }
            }
            event => {
                if matches!(event, TabAction::Select(_) | TabAction::Add) {
                    view.activate_command_tab(None, window, cx);
                }
                dispatch(view, event, window, cx);
            }
        },
    )
}
