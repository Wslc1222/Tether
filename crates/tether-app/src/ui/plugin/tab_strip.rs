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
        tabs.render(path, self.window, self.cx, move |view, event, _, cx| {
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
        })
    }
}
