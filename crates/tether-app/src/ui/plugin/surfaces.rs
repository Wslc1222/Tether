use gpui_kit::{
    assets::IconNamed,
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        tooltip::Tooltip,
        Icon,
    },
    *,
};
use serde_json::Value;
use tether_plugins::{HeaderActionMode, PluginSlot, PopoverSize};

use super::{tone_color, TetherWindow};
use crate::{
    icons::AppIcon,
    ui::{palette::Palette, CHROME_TOP, READING_WIDTH},
};

pub(super) fn plugin_icon(name: &str) -> Option<AppIcon> {
    AppIcon::ALL.iter().copied().find(|icon| {
        icon.path()
            .strip_prefix("icons/")
            .and_then(|path| path.strip_suffix(".svg"))
            == Some(name)
    })
}

impl TetherWindow {
    pub(in crate::ui) fn plugin_header_actions(&self, cx: &Context<Self>) -> Option<Div> {
        let buttons: Vec<_> = self
            .plugins
            .cards
            .values()
            .filter(|card| {
                card.running()
                    || (card.startup_enabled
                        && card.snapshot.manifest.activation
                            == tether_plugins::ActivationMode::OnDemand)
            })
            .flat_map(|card| {
                let plugin = &card.snapshot.manifest.id;
                card.snapshot
                    .manifest
                    .entries
                    .header_actions
                    .iter()
                    .map(move |action| {
                        let plugin = plugin.clone();
                        let id = action.id.clone();
                        let selector = format!("plugin-header-action:{plugin}:{id}");
                        let popover = action.mode == HeaderActionMode::Popover;
                        let selected = self
                            .plugins
                            .popover
                            .as_ref()
                            .is_some_and(|(owner, trigger)| owner == &plugin && trigger == &id);
                        let header_badge = badge(card.snapshot.header_badges.get(&id), cx);
                        let button = Button::new(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .ghost()
                            .size(px(28.))
                            .p_0()
                            .toggled(selected)
                            .text_color(Palette::current(cx).text_secondary)
                            .child(
                                Icon::new(plugin_icon(&action.icon).unwrap_or(AppIcon::Blocks))
                                    .size(px(15.)),
                            )
                            .tooltip(action.label.clone())
                            .accessibility_label(action.label.clone())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if !popover || view.toggle_plugin_popover(&plugin, &id, cx) {
                                    view.plugin_action(
                                        &plugin,
                                        &id,
                                        Value::Null,
                                        ("header_action", popover.then_some(PluginSlot::Popover)),
                                        |_| {},
                                        cx,
                                    );
                                }
                            }));
                        div()
                            .relative()
                            .child(button)
                            .children(header_badge)
                            .children(popover.then(|| self.plugin_popover_trigger()))
                    })
            })
            .collect();
        (!buttons.is_empty()).then(|| h_flex().gap_1().flex_shrink_0().children(buttons))
    }

    pub(in crate::ui) fn composer_footer(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let palette = Palette::current(cx);
        let items: Vec<_> =
            self.plugins
                .cards
                .values()
                .filter(|card| card.running() && card.snapshot.manifest.entries.composer_footer)
                .flat_map(|card| {
                    let manifest = &card.snapshot.manifest;
                    card.snapshot.status_items.iter().map(move |item| {
                        let plugin = manifest.id.clone();
                        let selector = format!("plugin-status-item:{plugin}:{}", item.id);
                        let tint = tone_color(item.tone.as_deref(), cx);
                        let tooltip = item.tooltip.as_ref().unwrap_or(&item.label).clone();
                        let action = item.action_id.clone();
                        let popover = action.as_ref().is_some_and(|id| {
                            manifest.entries.header_actions.iter().any(|entry| {
                                &entry.id == id && entry.mode == HeaderActionMode::Popover
                            })
                        });
                        let content = h_flex()
                            .gap_1()
                            .min_w_0()
                            .children(
                                item.icon
                                    .as_deref()
                                    .and_then(plugin_icon)
                                    .map(|icon| Icon::new(icon).size(px(12.)).flex_shrink_0()),
                            )
                            .child(
                                Label::new(item.label.clone())
                                    .text_xs()
                                    .min_w_0()
                                    .truncate(),
                            );
                        let background = tint.map_or(palette.soft_bg, |color| color.opacity(0.12));
                        let foreground = tint.unwrap_or(palette.text_secondary);
                        let element = if let Some(action) = action {
                            let payload = item.payload.clone().unwrap_or(Value::Null);
                            Button::new(SharedString::from(selector.clone()))
                                .debug_selector(move || selector.clone())
                                .ghost()
                                .h(px(22.))
                                .px_2()
                                .min_w_0()
                                .max_w_full()
                                .rounded(px(6.))
                                .bg(background)
                                .text_color(foreground)
                                .tooltip(tooltip)
                                .accessibility_label(item.label.clone())
                                .child(content)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    if popover {
                                        view.toggle_plugin_popover(&plugin, &action, cx);
                                    }
                                    view.plugin_action(
                                        &plugin,
                                        &action,
                                        payload.clone(),
                                        ("status_item", popover.then_some(PluginSlot::Popover)),
                                        |_| {},
                                        cx,
                                    );
                                }))
                                .into_any_element()
                        } else {
                            h_flex()
                                .id(SharedString::from(selector))
                                .h(px(22.))
                                .px_2()
                                .min_w_0()
                                .max_w_full()
                                .rounded(px(6.))
                                .bg(background)
                                .text_color(foreground)
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tooltip.clone())
                                        .max_w(px(320.))
                                        .build(window, cx)
                                })
                                .child(content)
                                .into_any_element()
                        };
                        div()
                            .relative()
                            .min_w_0()
                            .max_w_full()
                            .flex_shrink_0()
                            .child(element)
                            .children(popover.then(|| self.plugin_popover_trigger()))
                    })
                })
                .collect();
        (!items.is_empty()).then(|| {
            h_flex()
                .id("composer-footer")
                .debug_selector(|| "composer-footer".into())
                .mt(px(5.))
                .mx_auto()
                .w_full()
                .max_w(px(READING_WIDTH))
                .gap_1p5()
                .overflow_x_scroll()
                .children(items)
        })
    }

    fn plugin_popover_trigger(&self) -> impl IntoElement {
        let triggers = self.plugins.popover_triggers.clone();
        canvas(
            move |bounds, window, _| {
                let clipped = bounds.intersect(&window.content_mask().bounds);
                triggers.borrow_mut().push(clipped);
            },
            |_, (), _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn toggle_plugin_popover(
        &mut self,
        plugin: &str,
        trigger: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .plugins
            .popover
            .as_ref()
            .is_some_and(|(id, action)| id == plugin && action == trigger)
        {
            self.close_plugin_popover(cx);
            return false;
        }
        self.plugin_panel_open = false;
        self.plugins.popover = Some((plugin.into(), trigger.into()));
        self.set_overlay_open("plugin-popover", true, cx);
        cx.notify();
        true
    }

    pub(in crate::ui) fn close_plugin_popover(&mut self, cx: &mut Context<Self>) -> bool {
        if self.plugins.popover.take().is_none() {
            return false;
        }
        self.set_overlay_open("plugin-popover", false, cx);
        cx.notify();
        true
    }

    pub(in crate::ui) fn set_plugin_panel_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if open {
            self.close_plugin_popover(cx);
        }
        self.plugin_panel_open = open;
        cx.notify();
    }

    pub(in crate::ui) fn plugin_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let (plugin, _) = self.plugins.popover.as_ref()?;
        let card = self
            .plugins
            .cards
            .get_mut(plugin)
            .filter(|card| card.running())?;
        let width = match card.snapshot.manifest.popover_size {
            PopoverSize::Sm => 280.,
            PopoverSize::Md => 360.,
            PopoverSize::Lg => 480.,
        };
        let name = card.snapshot.manifest.name.clone();
        let content = card.render_slot(PluginSlot::Popover, window, cx);
        let palette = Palette::current(cx);
        let triggers = self.plugins.popover_triggers.clone();
        let menu_prefix = format!("plugin/Popover/{plugin}/");
        let available_width = (window.viewport_size().width - px(24.)).max(px(0.));
        let top = px(CHROME_TOP + 6.);
        // 浮卡滚动时也留出输入框底栏，保留状态胶囊的点击入口。
        let height = (window.viewport_size().height - top - px(56.)).max(px(0.));
        Some(deferred(
            v_flex()
                .id("plugin-popover")
                .debug_selector(|| "plugin-popover".into())
                .absolute()
                .top(top)
                .right(px(12.))
                .w(px(width).min(available_width))
                .max_h(height)
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(palette.control_border)
                .bg(palette.surface_bg)
                .shadow_lg()
                .occlude()
                .on_mouse_down_out(cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                    if !triggers
                        .borrow()
                        .iter()
                        .any(|bounds| bounds.contains(&event.position))
                        && !view
                            .open_overlays
                            .iter()
                            .any(|key| key.starts_with(&menu_prefix))
                    {
                        view.close_plugin_popover(cx);
                    }
                }))
                .child(
                    v_flex()
                        .id("plugin-popover-scroll")
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(content.unwrap_or_else(|| {
                            Label::new(format!("{name} · 正在加载…"))
                                .text_sm()
                                .text_color(palette.text_secondary)
                                .into_any_element()
                        })),
                ),
        ))
    }
}

use crate::ui::{View, SIDEBAR_WIDTH};
use gpui_kit::prelude::FluentBuilder as _;
use tether_plugins::{BadgeState, RailTarget, SidebarMode};

fn badge(state: Option<&BadgeState>, cx: &App) -> Option<Div> {
    let state = state.filter(|state| !state.is_empty())?;
    Some(
        div()
            .absolute()
            .top_0()
            .right_0()
            .rounded_full()
            .bg(Palette::current(cx).unread_dot)
            .text_color(gpui_kit::white())
            .when(state.count == 0, |el| el.size(px(7.)))
            .when(state.count > 0, |el| {
                el.px_1()
                    .text_size(px(9.))
                    .line_height(px(12.))
                    .child(state.count.to_string())
            }),
    )
}

impl super::PluginsState {
    pub(in crate::ui) fn sidebar_mode(&self, plugin: &str) -> SidebarMode {
        self.cards
            .get(plugin)
            .and_then(|card| {
                let manifest = &card.snapshot.manifest;
                manifest.entries.rail.as_ref().map(|entry| {
                    entry.effective_sidebar_mode(manifest.slots.contains(&PluginSlot::LeftSidebar))
                })
            })
            .unwrap_or(SidebarMode::Sessions)
    }
}

impl TetherWindow {
    pub(in crate::ui) fn plugin_rail(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut entries = Vec::new();
        for (id, card) in self.plugins.cards.iter().filter(|(_, c)| c.startup_enabled) {
            let Some(rail) = &card.snapshot.manifest.entries.rail else {
                continue;
            };
            if entries.is_empty() {
                entries.push(
                    div()
                        .flex_shrink_0()
                        .h(px(1.))
                        .w(px(24.))
                        .bg(Palette::current(cx).hairline)
                        .into_any_element(),
                );
            }
            let target = rail.target;
            let selected = match target {
                RailTarget::MainView => matches!(&self.view,View::Plugin(current) if current == id),
                RailTarget::RightPanel => {
                    self.plugin_panel_open && self.plugins.panel_plugin.as_ref() == Some(id)
                }
            };
            let selector = format!("plugin-rail:{id}");
            let id = id.clone();
            entries.push(
                div()
                    .flex_shrink_0()
                    .relative()
                    .child(
                        Button::new(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .ghost()
                            .size(px(32.))
                            .p_0()
                            .toggled(selected)
                            .icon(
                                Icon::new(plugin_icon(&rail.icon).unwrap_or(AppIcon::Blocks))
                                    .size(px(17.)),
                            )
                            .tooltip(rail.label.clone())
                            .accessibility_label(rail.label.clone())
                            .on_click(cx.listener(move |view, _, window, cx| match target {
                                RailTarget::MainView => {
                                    view.show_view(View::Plugin(id.clone()), window, cx)
                                }
                                RailTarget::RightPanel => {
                                    if view.view == View::BrainWeb {
                                        view.show_view(View::Plugins, window, cx);
                                    }
                                    view.plugins.panel_plugin = Some(id.clone());
                                    view.set_plugin_panel_open(true, cx);
                                }
                            })),
                    )
                    .children(badge(card.snapshot.rail_badge.as_ref(), cx))
                    .into_any_element(),
            );
        }
        entries
    }

    pub(in crate::ui) fn plugin_surface(
        &mut self,
        id: &str,
        slot: PluginSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = Palette::current(cx);
        let sidebar = slot == PluginSlot::LeftSidebar;
        let card = self.plugins.cards.get_mut(id);
        let title = card
            .as_ref()
            .map(|c| c.snapshot.manifest.name.clone())
            .unwrap_or_default();
        let content = card.and_then(|card| card.render_slot(slot, window, cx));
        v_flex()
            .debug_selector(move || {
                if sidebar {
                    "plugin-left-sidebar".into()
                } else {
                    "plugin-main-view".into()
                }
            })
            .min_h_0()
            .when(sidebar, |el| {
                el.w(px(SIDEBAR_WIDTH))
                    .flex_shrink_0()
                    .bg(palette.sidebar_bg)
                    .border_r_1()
                    .border_color(palette.hairline)
            })
            .when(!sidebar, |el| el.flex_1().min_w_0())
            .child(
                h_flex()
                    .h(px(CHROME_TOP))
                    .px_4()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(Label::new(title).text_sm().font_medium()),
            )
            .child(
                v_flex()
                    .id(if sidebar {
                        "plugin-sidebar-scroll"
                    } else {
                        "plugin-main-scroll"
                    })
                    .min_h_0()
                    .flex_1()
                    .p_3()
                    .overflow_y_scroll()
                    .children(content),
            )
    }

    pub(in crate::ui) fn sync_plugin_visibility(&mut self, panel: bool) {
        let Some(worker) = &self.plugins.worker else {
            return;
        };
        let mut visible = std::collections::BTreeSet::new();
        for (id, card) in self.plugins.cards.iter().filter(|(_, c)| c.startup_enabled) {
            for &slot in &card.snapshot.manifest.slots {
                let show = match slot {
                    PluginSlot::RightPanel => {
                        panel
                            && self
                                .plugins
                                .panel_plugin
                                .as_ref()
                                .is_none_or(|selected| selected == id)
                    }
                    PluginSlot::Popover => self
                        .plugins
                        .popover
                        .as_ref()
                        .is_some_and(|(owner, _)| owner == id),
                    PluginSlot::SettingsSection => self.view == View::Settings,
                    PluginSlot::MainView | PluginSlot::LeftSidebar => {
                        matches!(&self.view, View::Plugin(selected) if selected == id)
                            && (slot == PluginSlot::MainView
                                || self.plugins.sidebar_mode(id) == SidebarMode::Plugin)
                    }
                };
                if show {
                    visible.insert((id.clone(), slot));
                }
            }
        }
        for (id, slot) in self.plugins.visible.difference(&visible) {
            worker.set_visible(id, *slot, false);
        }
        for (id, slot) in visible.difference(&self.plugins.visible) {
            worker.set_visible(id, *slot, true);
        }
        self.plugins.visible = visible;
    }
}

impl TetherWindow {
    pub(in crate::ui) fn plugin_tags(
        &self,
        session: &str,
        request: Option<&str>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let turn = request.map(|r| (session.to_owned(), r.to_owned()));
        let source = if turn.is_some() {
            "turn_annotation"
        } else {
            "session_tag"
        };
        self.plugins
            .cards
            .iter()
            .filter(|(_, card)| card.running())
            .flat_map(|(owner, card)| {
                let items = match &turn {
                    Some(key) => card.snapshot.turn_annotations.get(key).map(Vec::as_slice),
                    None => card
                        .snapshot
                        .session_tags
                        .get(session)
                        .map(std::slice::from_ref),
                };
                items.into_iter().flatten().map(move |item| {
                    let chip = crate::ui::pill(item.label.clone(), cx);
                    let Some(action) = item.action_id.clone() else {
                        return chip.into_any_element();
                    };
                    let owner = owner.clone();
                    let payload = item.payload.clone().unwrap_or(Value::Null);
                    chip.id(SharedString::from(format!("{source}/{owner}/{}", item.id)))
                        .cursor_pointer()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            cx.stop_propagation();
                            view.plugin_action(
                                &owner,
                                &action,
                                payload.clone(),
                                (source, None),
                                |_| {},
                                cx,
                            );
                        }))
                        .into_any_element()
                })
            })
            .collect()
    }

    pub(in crate::ui) fn plugin_menu_entries(
        &self,
        message: bool,
    ) -> Vec<(String, tether_plugins::MenuItemSpec)> {
        self.plugins
            .cards
            .iter()
            .filter(|(_, card)| card.startup_enabled)
            .flat_map(|(owner, card)| {
                let menus = &card.snapshot.manifest.menus;
                (if message {
                    &menus.message
                } else {
                    &menus.session
                })
                .iter()
                .map(|item| (owner.clone(), item.clone()))
            })
            .collect()
    }
}

pub(in crate::ui) fn append_plugin_menu(
    mut menu: gpui_kit::component::menu::PopupMenu,
    entries: &[(String, tether_plugins::MenuItemSpec)],
    payload: Value,
    source: &'static str,
    view: &WeakEntity<TetherWindow>,
) -> gpui_kit::component::menu::PopupMenu {
    use gpui_kit::component::menu::PopupMenuItem;
    for (owner, item) in entries {
        let view = view.clone();
        let payload = payload.clone();
        let owner = owner.clone();
        let action = item.id.clone();
        menu = menu.item(
            PopupMenuItem::new(item.label.clone())
                .when_some(item.icon.as_deref().and_then(plugin_icon), |i, icon| {
                    i.icon(Icon::new(icon))
                })
                .disabled(
                    item.requires_selection
                        && payload["selected_text"].as_str().is_none_or(str::is_empty),
                )
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.plugin_action(
                            &owner,
                            &action,
                            payload.clone(),
                            (source, None),
                            |_| {},
                            cx,
                        )
                    });
                }),
        );
    }
    menu
}
