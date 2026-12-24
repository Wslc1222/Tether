use gpui_kit::{
    assets::IconNamed,
    base::{h_flex, v_flex, FocusTrapElement, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        tooltip::Tooltip,
        ActiveTheme, Icon, Selectable,
    },
    *,
};
use serde_json::Value;
use tether_plugins::{
    ActivationMode, ContextRequirement, HeaderActionMode, HeaderActionPlacement, HeaderActionSpec,
    ModalSize, PluginSlot, PopoverSize,
};

use super::{icon_button, tone_color, PluginCard, PluginPopoverState, Surface, TetherWindow};
use crate::{
    icons::AppIcon,
    ui::{
        palette::{
            tabular_numbers, Palette, RADIUS_CARD, RADIUS_CONTROL, RADIUS_DIALOG, RADIUS_MICRO,
        },
        View, CHROME_TOP, RAIL_WIDTH, SIDEBAR_WIDTH,
    },
};
#[cfg(target_os = "macos")]
use crate::{
    plugin_webview::{PluginPage, PluginWebReply, PluginWebRequest, PluginWebViewHost},
    webview::{ensure_gpui_first_responder, gpui_native_view},
};

pub(in crate::ui) fn plugin_icon(name: &str) -> Option<AppIcon> {
    match name {
        "brain" => return Some(AppIcon::Bot),
        "wrap-text" => return Some(AppIcon::WrapText),
        _ => {}
    }
    AppIcon::ALL.iter().copied().find(|icon| {
        icon.path()
            .strip_prefix("icons/")
            .and_then(|path| path.strip_suffix(".svg"))
            == Some(name)
    })
}

const DEFAULT_POPOVER_WIDTH: f32 = 288.;

impl PluginCard {
    fn popover_width(&self) -> Pixels {
        px(match self.snapshot.manifest.popover_size {
            PopoverSize::Sm => 260.,
            PopoverSize::Md => DEFAULT_POPOVER_WIDTH,
            PopoverSize::Lg => 340.,
        })
    }

    pub(super) fn popover_available(&self) -> bool {
        self.startup_enabled
            && self.snapshot.enabled
            && (self.running() || self.snapshot.manifest.activation == ActivationMode::OnDemand)
    }
}

impl TetherWindow {
    // 同一个入口的可见性、RPC 打开和自动停靠必须基于同一份业务焦点。
    fn context_action_allowed(&self, card: &PluginCard, action: &HeaderActionSpec) -> bool {
        let manifest = &card.snapshot.manifest;
        if manifest.slots.contains(&PluginSlot::MainView) && action.requires.is_empty() {
            return matches!(&self.view, View::Plugin(id) if id == &manifest.id);
        }
        let runners = match &self.view {
            View::Command => self.state.runners.iter().any(|runner| runner.available),
            View::Plugin(id) => {
                let Some(owner) = self.plugins.cards.get(id).filter(|owner| {
                    owner.snapshot.enabled
                        && owner
                            .snapshot
                            .manifest
                            .entries
                            .rail
                            .as_ref()
                            .is_some_and(|rail| rail.context_actions)
                }) else {
                    return false;
                };
                owner
                    .snapshot
                    .view_context
                    .as_ref()
                    .is_some_and(|focus| !focus.runner_ids.is_empty())
            }
            _ => return false,
        };
        if action.requires.is_empty() {
            return true;
        }
        let focus = self.file_context(&super::FileSource::Focus);
        action.requires.iter().all(|requirement| match requirement {
            ContextRequirement::Workspace => focus.workspace_id.is_some(),
            ContextRequirement::Session => focus.session_id.is_some(),
            ContextRequirement::Runners => runners,
        })
    }

    fn overlay_only(action: &HeaderActionSpec) -> bool {
        action.placement == HeaderActionPlacement::System
    }

    fn automatic_popovers(&self) -> impl Iterator<Item = (&String, &HeaderActionSpec)> {
        self.plugins
            .cards
            .iter()
            .filter(|(_, card)| card.popover_available())
            .flat_map(move |(plugin, card)| {
                card.snapshot
                    .manifest
                    .entries
                    .header_actions
                    .iter()
                    .filter(move |action| {
                        action.mode == HeaderActionMode::Popover
                            && !Self::overlay_only(action)
                            && self.context_action_allowed(card, action)
                    })
                    .map(move |action| (plugin, action))
            })
    }

    // 新槽位独占同一网页，其他声明式槽位和后台标签保留。
    pub(in crate::ui) fn select_webview_slot(
        &mut self,
        id: &str,
        slot: PluginSlot,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self.plugins.cards.get(id) else {
            return;
        };
        let manifest = &card.snapshot.manifest;
        if !manifest.webview_owns(slot) {
            return;
        }
        if slot != PluginSlot::CommandTab
            && self.plugins.active_command_tab.as_deref() == Some(id)
            && manifest.webview_owns(PluginSlot::CommandTab)
        {
            self.plugins.active_command_tab = None;
        }
        if slot != PluginSlot::RightPanel && manifest.webview_owns(PluginSlot::RightPanel) {
            if self.persistent_panel_owner() == Some(id) {
                self.set_plugin_panel_open(false, cx);
                self.plugins.panel_plugin = None;
            }
            if self.plugins.inspector.as_deref() == Some(id) {
                self.dismiss_visible_panel(cx);
            }
        }
    }

    fn declarative_inspector(&self) -> bool {
        self.plugins.inspector.as_ref().is_some_and(|id| {
            self.plugins
                .cards
                .get(id)
                .is_some_and(|card| !card.snapshot.manifest.webview_owns(PluginSlot::RightPanel))
        })
    }

    pub(in crate::ui) fn plugin_webview_target(&self) -> Option<(&str, PluginSlot)> {
        let owns = |id: &str, slot| {
            self.plugins.cards.get(id).is_some_and(|card| {
                card.snapshot.enabled && card.snapshot.manifest.webview_owns(slot)
            })
        };
        if let Some(id) = self
            .plugins
            .inspector
            .as_deref()
            .filter(|id| owns(id, PluginSlot::RightPanel))
        {
            return Some((id, PluginSlot::RightPanel));
        }
        if let Some(id) = self
            .persistent_panel_owner()
            .filter(|id| owns(id, PluginSlot::RightPanel))
        {
            return Some((id, PluginSlot::RightPanel));
        }
        let (id, slot) = match &self.view {
            View::Plugin(id) => (id.as_str(), PluginSlot::MainView),
            View::Command => (
                self.plugins.active_command_tab.as_deref()?,
                PluginSlot::CommandTab,
            ),
            _ => return None,
        };
        owns(id, slot).then_some((id, slot))
    }

    #[cfg(target_os = "macos")]
    pub(in crate::ui) fn sync_plugin_webview(&self, window: &Window) {
        let page = (|| {
            let (id, _) = self.plugin_webview_target()?;
            let snapshot = &self.plugins.cards.get(id)?.snapshot;
            let spec = snapshot
                .manifest
                .webview
                .as_ref()
                .filter(|_| snapshot.enabled)?;
            Some(PluginPage {
                id: id.to_owned(),
                restart_count: snapshot.restart_count,
                directory: snapshot.manifest_path.parent()?.to_owned(),
                entry: spec.entry.clone(),
            })
        })();
        let id = page.as_ref().map(|page| page.id.clone());
        if let Some(generation) = PluginWebViewHost::activate(&self.plugin_webview, page) {
            ensure_gpui_first_responder(window);
            if let Some(worker) = &self.plugins.worker {
                worker.set_active_webview(id, generation);
            }
        }
        // 右栏被替换后底层 canvas 不再参与 paint，须主动隐藏原生视图。
        if self.declarative_inspector() {
            self.plugin_webview.borrow_mut().occlude();
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(in crate::ui) fn plugin_webview_occluded(&self) -> bool {
        let panel = self
            .plugin_webview_target()
            .is_some_and(|(_, slot)| slot == PluginSlot::RightPanel);
        self.declarative_inspector()
            || self
                .open_overlays
                .iter()
                .any(|key| !panel || key.as_str() != "plugin-right-panel")
            || self.model_picker.is_some()
            || (self.view == View::Command && self.slash_composer.is_open())
            || self.open_session_menu.is_some()
            || self.open_workspace_menu.is_some()
            || self.open_workspace_group_menu.is_some()
    }

    pub(in crate::ui) fn plugin_header_actions(
        &self,
        placement: HeaderActionPlacement,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let system = placement == HeaderActionPlacement::System;
        let buttons: Vec<_> = self
            .plugins
            .cards
            .values()
            .filter(|card| card.popover_available())
            .flat_map(|card| {
                let manifest = &card.snapshot.manifest;
                let plugin = &manifest.id;
                let hidden = matches!(&self.view, View::Plugin(owner) if owner == plugin)
                    && manifest
                        .entries
                        .rail
                        .as_ref()
                        .is_some_and(|rail| rail.hides_host_header());
                manifest
                    .entries
                    .header_actions
                    .iter()
                    .filter(move |action| {
                        action.placement == placement
                            && (system || !hidden && self.context_action_allowed(card, action))
                    })
                    .map(move |action| {
                        let plugin = plugin.clone();
                        let id = action.id.clone();
                        let selector = if system {
                            format!("plugin-system-action:{plugin}:{id}")
                        } else {
                            format!("plugin-header-action:{plugin}:{id}")
                        };
                        let popover = action.mode == HeaderActionMode::Popover;
                        let selected = self.plugins.popover.as_ref().is_some_and(|popover| {
                            popover.plugin_id == plugin && popover.action_id == id
                        });
                        let header_badge =
                            badge(card.snapshot.header_badges.get(&id), cx).map(|badge| {
                                let name = format!("plugin-header-badge:{plugin}:{id}");
                                badge.debug_selector(move || name.clone())
                            });
                        let button = Button::new(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .ghost()
                            .size(px(if system { 32. } else { 28. }))
                            .p_0()
                            .selected(selected)
                            .toggled(selected)
                            .text_color(Palette::current(cx).text_secondary)
                            .child(
                                Icon::new(plugin_icon(&action.icon).unwrap_or(AppIcon::Blocks))
                                    .size(px(if system { 17. } else { 15. })),
                            )
                            .tooltip(action.label.clone())
                            .accessibility_label(action.label.clone())
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.activate_plugin_header_action(
                                    &plugin, &id, popover, window, cx,
                                );
                            }));
                        div()
                            .relative()
                            .child(button)
                            .children(header_badge)
                            .children(popover.then(|| self.plugin_popover_trigger()))
                            .when(
                                system
                                    || !popover
                                        && card
                                            .snapshot
                                            .manifest
                                            .slots
                                            .contains(&PluginSlot::RightPanel),
                                |el| {
                                    el.child(super::OverlayTrigger::wrap(
                                        div().absolute().inset_0().into_any_element(),
                                        &self.plugins.right_panel_triggers,
                                    ))
                                },
                            )
                    })
            })
            .collect();
        (!buttons.is_empty()).then(|| {
            let layout = if system {
                v_flex().items_center().gap(px(11.))
            } else {
                h_flex().gap_1()
            };
            layout.flex_shrink_0().children(buttons)
        })
    }

    pub(in crate::ui) fn composer_footer(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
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
                        let trigger = action.is_some() && (popover || item.popover_trigger);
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
                        let (background, foreground) = if item.active {
                            (palette.selection(), palette.accent)
                        } else {
                            (background, foreground)
                        };
                        let element = if let Some(action) = action {
                            let payload = item.payload.clone().unwrap_or(Value::Null);
                            Button::new(SharedString::from(selector.clone()))
                                .debug_selector(move || selector.clone())
                                .ghost()
                                .h(px(22.))
                                .px_2()
                                .min_w_0()
                                .max_w_full()
                                .rounded(RADIUS_CONTROL)
                                .bg(background)
                                .text_color(foreground)
                                .tooltip(tooltip)
                                .accessibility_label(item.label.clone())
                                .child(content)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    if popover {
                                        view.toggle_plugin_popover(&plugin, &action, window, cx);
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
                                .id(SharedString::from(selector.clone()))
                                .debug_selector(move || selector.clone())
                                .h(px(22.))
                                .px_2()
                                .min_w_0()
                                .max_w_full()
                                .rounded(RADIUS_CONTROL)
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
                            .children(trigger.then(|| self.plugin_popover_trigger()))
                    })
                })
                .collect();
        let mut available = window.viewport_size().width - self.left_chrome_width();
        if self.plugin_panel_visible(window) {
            available -= self.right_panel_width(window);
        } else if let Some(card) = self
            .plugins
            .popover
            .as_ref()
            .filter(|p| p.docked)
            .and_then(|p| self.plugins.cards.get(&p.plugin_id))
        {
            available -= card.popover_width() + px(12.);
        }
        let show_hint = available >= px(640.);
        (show_hint || !items.is_empty()).then(|| {
            crate::ui::chat::composer::footer()
                .id("composer-footer")
                .debug_selector(|| "composer-footer".into())
                .h(px(22.))
                .mt(px(10.))
                .gap_2()
                .child(
                    h_flex()
                        .id("composer-status-items")
                        .flex_1()
                        .min_w_0()
                        .gap_1p5()
                        .overflow_x_scroll()
                        .children(items),
                )
                .when(show_hint, |footer| {
                    footer.child(
                        div()
                            .debug_selector(|| "composer-send-hint".into())
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .pr(px(14.))
                            .child("Enter 发送消息"),
                    )
                })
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

    fn activate_plugin_header_action(
        &mut self,
        plugin: &str,
        action: &str,
        popover: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !popover || self.toggle_plugin_popover(plugin, action, window, cx) {
            self.plugin_action(
                plugin,
                action,
                Value::Null,
                ("header_action", popover.then_some(PluginSlot::Popover)),
                |_| {},
                cx,
            );
        }
    }

    fn toggle_plugin_popover(
        &mut self,
        plugin: &str,
        action_id: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .plugins
            .popover
            .as_ref()
            .is_some_and(|popover| popover.plugin_id == plugin && popover.action_id == action_id)
        {
            self.dismiss_plugin_popover(cx);
            return false;
        }
        self.open_plugin_popover(plugin, action_id, window, cx)
    }

    pub(super) fn open_plugin_popover(
        &mut self,
        plugin: &str,
        action_id: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(card) = self
            .plugins
            .cards
            .get(plugin)
            .filter(|card| card.popover_available())
        else {
            return false;
        };
        let Some(action) = card
            .snapshot
            .manifest
            .entries
            .header_actions
            .iter()
            .find(|action| action.id == action_id && action.mode == HeaderActionMode::Popover)
        else {
            return false;
        };
        let transient = Self::overlay_only(action);
        if self.view == View::BotWeb
            || (action.placement == HeaderActionPlacement::Context
                && !self.context_action_allowed(card, action))
        {
            return false;
        }
        let docked = !transient && self.popover_can_dock(window, card.popover_width());
        if !transient {
            self.plugins.inspector = None;
            self.set_plugin_panel_open(false, cx);
            self.plugins.popover_dismissed_views.remove(&self.view);
            self.plugins
                .last_popover
                .insert(self.view.clone(), (plugin.into(), action_id.into()));
        }
        self.plugins.popover = Some(PluginPopoverState {
            plugin_id: plugin.into(),
            action_id: action_id.into(),
            docked,
            transient,
        });
        self.set_overlay_open("plugin-popover", !docked, cx);
        cx.notify();
        true
    }

    pub(super) fn dismiss_plugin_popover(&mut self, cx: &mut Context<Self>) -> bool {
        let transient = self.plugins.popover.as_ref().is_some_and(|p| p.transient);
        if self.close_plugin_popover(cx) {
            if transient {
                return true;
            }
            self.plugins
                .popover_dismissed_views
                .insert(self.view.clone());
            return true;
        }
        false
    }

    pub(in crate::ui) fn close_plugin_popover(&mut self, cx: &mut Context<Self>) -> bool {
        if self.plugins.popover.take().is_none() {
            return false;
        }
        self.set_overlay_open("plugin-popover", false, cx);
        cx.notify();
        true
    }

    pub(in crate::ui) fn plugin_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let live = self.plugins.modal.is_some();
        let sample = super::motion::presence(
            "plugin-modal-layer",
            live,
            cx.theme().motion_tokens().duration_normal,
            window,
            cx,
        );
        if !sample.should_render() {
            if let Some(modal) = self
                .plugins
                .exiting_modal
                .take()
                .filter(|modal| modal.focus.is_focused(window))
            {
                super::rpc::restore_focus(modal.return_focus, window, cx);
            }
            self.set_overlay_open("plugin-modal", false, cx);
            return None;
        }
        if live {
            self.plugins.exiting_modal = None;
        }
        let modal = self
            .plugins
            .modal
            .as_ref()
            .or(self.plugins.exiting_modal.as_ref())?;
        let progress = sample.progress;
        let viewport = window.viewport_size();
        let full = modal.size == ModalSize::Full;
        let width = match modal.size {
            ModalSize::Sm => px(420.),
            ModalSize::Md => px(540.),
            ModalSize::Lg => px(680.),
            ModalSize::Full => (viewport.width * 0.9).min(px(1360.)),
        };
        let palette = Palette::current(cx);
        let workspace = self.plugin_markdown_workspace();
        let dismiss_on_backdrop = live
            && self.plugins.dialog.is_none()
            && self.model_picker.is_none()
            && !self.plugin_slot_menu_open(PluginSlot::Modal, &modal.plugin_id);
        let card = self.plugins.cards.get_mut(&modal.plugin_id)?;
        let content = card.render_slot(
            PluginSlot::Modal,
            full,
            workspace.as_deref(),
            &self.state,
            &self.thumbnails,
            &self.plugins.right_panel_triggers,
            &self.plugins.popover_triggers,
            &mut None,
            window,
            cx,
        );
        Some(
            deferred(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_4()
                    .child(
                        div()
                            .id("plugin-modal-backdrop")
                            .absolute()
                            .inset_0()
                            .occlude()
                            .bg(black().opacity(0.35 * progress))
                            .when(dismiss_on_backdrop, |el| {
                                el.on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|view, _, window, cx| {
                                        view.close_plugin_modal(window, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                            }),
                    )
                    .child(
                        super::motion::moving_surface(
                            v_flex()
                                .id("plugin-modal")
                                .debug_selector(|| "plugin-modal".into())
                                .role(Role::Dialog)
                                .aria_label(modal.title.clone())
                                .w(width)
                                .max_w_full()
                                .map(|el| {
                                    if full {
                                        el.h(viewport.height * 0.88)
                                    } else {
                                        el.max_h(viewport.height * 0.82)
                                    }
                                })
                                .overflow_hidden()
                                .rounded(RADIUS_DIALOG)
                                .bg(palette.surface_bg)
                                .relative()
                                .top(px(12. * (1. - progress)))
                                .occlude()
                                .child(
                                    h_flex()
                                        .flex_shrink_0()
                                        .gap_2()
                                        .px_4()
                                        .py_2()
                                        .border_b_1()
                                        .border_color(palette.hairline)
                                        .child(
                                            Label::new(modal.title.clone())
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .font_semibold(),
                                        )
                                        .child(
                                            icon_button(
                                                "close-plugin-modal",
                                                AppIcon::Close,
                                                "关闭弹窗",
                                            )
                                            .debug_selector(|| "close-plugin-modal".into())
                                            .flex_shrink_0()
                                            .on_click(
                                                cx.listener(|view, _, window, cx| {
                                                    view.close_plugin_modal(window, cx);
                                                }),
                                            ),
                                        ),
                                )
                                .child(
                                    v_flex()
                                        .id(SharedString::from(format!(
                                            "plugin-modal-body:{}",
                                            modal.plugin_id
                                        )))
                                        .debug_selector(|| "plugin-modal-body".into())
                                        .min_h_0()
                                        .min_w_0()
                                        .map(|el| {
                                            if full {
                                                el.flex_1().p_2().overflow_hidden()
                                            } else {
                                                el.p_4().overflow_y_scroll()
                                            }
                                        })
                                        .children(content),
                                ),
                            progress,
                        )
                        .map(|layer| {
                            if live {
                                layer
                                    .focus_trap("plugin-modal-focus", &modal.focus)
                                    .into_any_element()
                            } else {
                                layer
                                    .track_focus(&modal.focus)
                                    .child(div().absolute().inset_0().occlude())
                                    .into_any_element()
                            }
                        }),
                    ),
            )
            .with_priority(1),
        )
    }

    pub(in crate::ui) fn switch_view_panel(&mut self, view: &View, cx: &mut Context<Self>) {
        if let Some(owner) = self.persistent_panel_owner().map(str::to_owned) {
            self.plugins.parked_panels.insert(self.view.clone(), owner);
        }
        self.plugins.inspector = None;
        self.set_plugin_panel_open(false, cx);
        self.plugins.panel_plugin = None;
        // 只恢复所属视图的持久辅栏。已激活的网页标签优先占用原生视图。
        if let Some(id) = self.plugins.parked_panels.remove(view) {
            if self.plugins.right_panel_allowed(&id, view)
                && !(*view == View::Command
                    && self.plugins.active_command_tab.as_ref() == Some(&id)
                    && self.plugins.cards[&id]
                        .snapshot
                        .manifest
                        .webview_owns(tether_plugins::PluginSlot::CommandTab))
            {
                self.plugins.panel_plugin = Some(id);
                self.plugin_panel_open = true;
                self.plugins.exiting_panel = None;
            }
        }
    }

    pub(in crate::ui) fn panel_open(&self) -> bool {
        self.plugins.inspector.is_some() || self.plugin_panel_open
    }

    pub(in crate::ui) fn persistent_panel_owner(&self) -> Option<&str> {
        if self.plugin_panel_open {
            self.plugins.persistent_panel_target(&self.view)
        } else {
            None
        }
    }

    pub(in crate::ui) fn open_inspector(&mut self, plugin: String, cx: &mut Context<Self>) {
        self.dismiss_plugin_popover(cx);
        self.plugins.exiting_panel = None;
        self.select_webview_slot(&plugin, PluginSlot::RightPanel, cx);
        // 同一个右栏槽位不能同时充当底层辅栏和顶层检视器。
        let reuse = self.persistent_panel_owner() == Some(plugin.as_str());
        self.plugins.inspector = (!reuse).then_some(plugin);
        cx.notify();
    }

    pub(in crate::ui) fn dismiss_visible_panel(&mut self, cx: &mut Context<Self>) -> bool {
        if self.plugins.inspector.take().is_some() {
            if self.plugin_panel_open {
                let restore = self
                    .plugins
                    .persistent_panel_target(&self.view)
                    .is_some_and(|id| {
                        let card = &self.plugins.cards[id];
                        let manifest = &card.snapshot.manifest;
                        let conflict = match &self.view {
                            View::Command => {
                                self.plugins.active_command_tab.as_deref() == Some(id)
                                    && manifest.webview_owns(PluginSlot::CommandTab)
                            }
                            View::Plugin(owner) => {
                                owner == id && manifest.webview_owns(PluginSlot::MainView)
                            }
                            _ => false,
                        };
                        card.snapshot.enabled
                            && !(conflict && manifest.webview_owns(PluginSlot::RightPanel))
                    });
                if !restore {
                    self.plugin_panel_open = false;
                    self.plugins.panel_plugin = None;
                }
            }
            self.plugins.exiting_panel = None;
            if !self.plugin_panel_open {
                self.set_overlay_open("plugin-right-panel", false, cx);
            }
            cx.notify();
            return true;
        }
        self.set_plugin_panel_open(false, cx)
    }

    pub(in crate::ui) fn set_plugin_panel_open(
        &mut self,
        open: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if open {
            self.dismiss_plugin_popover(cx);
            self.plugins.exiting_panel = None;
            if let Some(id) = self
                .plugins
                .persistent_panel_target(&self.view)
                .map(str::to_owned)
            {
                self.select_webview_slot(&id, PluginSlot::RightPanel, cx);
            }
        } else if self.plugins.inspector.is_some() {
            self.plugins.exiting_panel = None;
        } else if cx.reduce_motion() {
            self.set_overlay_open("plugin-right-panel", false, cx);
            self.plugins.exiting_panel = None;
        } else if self.plugin_panel_open {
            self.plugins.exiting_panel = self.plugins.panel_plugin.clone();
        }
        let changed = self.plugin_panel_open != open;
        self.plugin_panel_open = open;
        cx.notify();
        changed
    }

    pub(in crate::ui) fn auto_open_plugin_popover(
        &mut self,
        panel_visible: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.popover.as_ref().is_some_and(|p| {
            !self.plugins.cards.get(&p.plugin_id).is_some_and(|card| {
                card.popover_available()
                    && card
                        .snapshot
                        .manifest
                        .entries
                        .header_actions
                        .iter()
                        .any(|a| {
                            a.id == p.action_id
                                && (a.placement == HeaderActionPlacement::System
                                    || self.context_action_allowed(card, a))
                        })
            })
        }) {
            self.close_plugin_popover(cx);
        }
        let viewport_width = window.viewport_size().width;
        let left_chrome = self.left_chrome_width();
        let cards = &self.plugins.cards;
        let can_dock = |plugin: &String| {
            viewport_width
                >= Self::popover_docking_threshold(left_chrome, cards[plugin].popover_width())
        };
        let dockable = {
            let mut actions = self.automatic_popovers().peekable();
            if actions.peek().is_some() {
                actions.any(|(plugin, _)| can_dock(plugin))
            } else {
                viewport_width
                    >= Self::popover_docking_threshold(
                        px(RAIL_WIDTH + SIDEBAR_WIDTH),
                        px(DEFAULT_POPOVER_WIDTH),
                    )
            }
        };
        if self.plugins.popover_was_dockable.replace(dockable) == Some(false) && dockable {
            self.plugins.popover_dismissed_views.clear();
        }
        if !dockable
            || self.plugins.popover.is_some()
            || self.plugins.popover_dismissed_views.contains(&self.view)
            || panel_visible
            || self.plugins.dialog.is_some()
            || self.plugins.modal.is_some()
        {
            return;
        }

        let remembered = self.plugins.last_popover.get(&self.view);
        // 同优先级保留插件 ID 和清单顺序。首次进入主视图先展示它自己的私有浮卡。
        let preferred = self
            .automatic_popovers()
            .filter(|(plugin, _)| can_dock(plugin))
            .min_by_key(|(plugin, action)| {
                if remembered.is_some_and(|(id, key)| id == *plugin && key == &action.id) {
                    0
                } else if matches!(&self.view, View::Plugin(owner) if owner == *plugin)
                    && action.requires.is_empty()
                {
                    1
                } else {
                    2
                }
            });
        if let Some((plugin, action)) = preferred {
            let (plugin, action) = (plugin.clone(), action.id.clone());
            self.activate_plugin_header_action(&plugin, &action, true, window, cx);
        }
    }

    pub(in crate::ui) fn plugin_popover(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(bool, Stateful<Div>)> {
        let popover = self.plugins.popover.as_ref()?;
        let plugin = popover.plugin_id.clone();
        let action_id = popover.action_id.clone();
        let width = self.plugins.cards.get(&plugin)?.popover_width();
        let system = popover.transient;
        let docked = !system && self.popover_can_dock(window, width);
        if !docked && popover.docked {
            self.close_plugin_popover(cx);
            return None;
        }
        let sample = super::motion::presence(
            "plugin-popover-layer",
            !docked,
            if docked {
                std::time::Duration::ZERO
            } else {
                std::time::Duration::from_millis(150)
            },
            window,
            cx,
        );
        self.set_overlay_open("plugin-popover", !docked, cx);
        self.plugins.popover.as_mut()?.docked = docked;

        let scroll_id = SharedString::from(format!("plugin-popover-scroll:{plugin}:{action_id}"));
        let palette = Palette::current(cx);
        let title = self
            .plugins
            .cards
            .get(&plugin)?
            .snapshot
            .manifest
            .entries
            .header_actions
            .iter()
            .find(|action| action.id == action_id)?
            .label
            .clone();
        let workspace = self.plugin_markdown_workspace();
        let card = self.plugins.cards.get_mut(&plugin)?;
        let content = card.render_slot(
            PluginSlot::Popover,
            false,
            workspace.as_deref(),
            &self.state,
            &self.thumbnails,
            &self.plugins.right_panel_triggers,
            &self.plugins.popover_triggers,
            &mut None,
            window,
            cx,
        );
        let top = px(CHROME_TOP + 6.);
        let progress = if docked { 1. } else { sample.progress };
        let viewport = window.viewport_size();
        let (bottom_space, height_limit) = if docked { (16., 560.) } else { (56., 480.) };
        let height = (viewport.height - top - px(bottom_space))
            .min(px(height_limit))
            .max(px(0.));
        let triggers = self.plugins.popover_triggers.clone();
        let show_header = card.snapshot.manifest.popover_header;
        let card = v_flex()
            .id("plugin-popover")
            .debug_selector(|| "plugin-popover".into())
            .flex_shrink_0()
            .w(width)
            .max_w((viewport.width - px(24.)).max(px(0.)))
            .max_h(height)
            .overflow_hidden()
            .rounded(RADIUS_CARD)
            .bg(palette.surface_bg)
            .when(docked, |card| {
                card.border_1().border_color(palette.hairline)
            })
            .when(!docked, |card| {
                let viewport = Bounds::new(Point::default(), viewport);
                super::motion::moving_surface(
                    card.absolute()
                        .map(|card| {
                            if system {
                                card.left(px(RAIL_WIDTH + 10.))
                                    .bottom(px(52. - 8. * (1. - progress)))
                            } else {
                                card.top(top - px(8. * (1. - progress))).right(px(12.))
                            }
                        })
                        .occlude()
                        .on_mouse_down_out(cx.listener(
                            move |view, event: &MouseDownEvent, _, cx| {
                                if viewport.contains(&event.position)
                                    && !triggers
                                        .borrow()
                                        .iter()
                                        .any(|bounds| bounds.contains(&event.position))
                                    && !view.plugin_slot_menu_open(PluginSlot::Popover, &plugin)
                                {
                                    view.dismiss_plugin_popover(cx);
                                }
                            },
                        )),
                    progress,
                )
            })
            .when(show_header, |card| {
                card.child(
                    h_flex()
                        .debug_selector(|| "plugin-popover-header".into())
                        .h(px(32.))
                        .flex_shrink_0()
                        .gap_1()
                        .px_2()
                        .border_b_1()
                        .border_color(palette.hairline)
                        .child(
                            Label::new(title)
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_medium(),
                        )
                        .child(
                            icon_button("close-plugin-popover", AppIcon::Close, "关闭浮卡")
                                .debug_selector(|| "close-plugin-popover".into())
                                .size(px(22.))
                                .text_color(palette.text_secondary)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.dismiss_plugin_popover(cx);
                                })),
                        ),
                )
            })
            .child(super::motion::enter(
                v_flex()
                    .id(scroll_id.clone())
                    .min_h_0()
                    .p_2p5()
                    .overflow_y_scroll()
                    .child(content.unwrap_or_else(|| {
                        Label::new("正在加载…")
                            .text_sm()
                            .text_color(palette.text_secondary)
                            .into_any_element()
                    })),
                (ElementId::from("popover-content"), scroll_id),
                super::motion::HOVER,
                point(px(0.), px(0.)),
                false,
                cx,
            ));
        Some((docked, card))
    }
}

use gpui_kit::prelude::FluentBuilder as _;
use tether_plugins::{BadgeState, RailEntrySpec, SidebarMode};

fn badge(state: Option<&BadgeState>, cx: &App) -> Option<Div> {
    let state = state.filter(|state| !state.is_empty())?;
    let palette = Palette::current(cx);
    Some(
        div()
            .absolute()
            .top_0()
            .right_0()
            .bg(palette.unread_dot)
            .text_color(palette.accent_foreground)
            .when(state.count == 0, |el| el.size(px(7.)).rounded_full())
            .when(state.count > 0, |el| {
                el.rounded(RADIUS_MICRO)
                    .px_1()
                    .text_size(px(9.))
                    .line_height(px(12.))
                    .font_features(tabular_numbers())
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

    pub(in crate::ui) fn rail_entries(
        &self,
    ) -> impl Iterator<Item = (&str, (&RailEntrySpec, Option<&BadgeState>))> {
        self.cards
            .iter()
            .filter(|(_, card)| card.rail_enabled())
            .filter_map(|(id, card)| {
                let entry = card.snapshot.manifest.entries.rail.as_ref()?;
                Some((id.as_str(), (entry, card.snapshot.rail_badge.as_ref())))
            })
    }
}

impl TetherWindow {
    pub(in crate::ui) fn plugin_main_header(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let workspace = self.plugin_markdown_workspace();
        let mut tools = self.plugin_header_actions(HeaderActionPlacement::Context, cx);
        let webview = self.plugin_webview_target() == Some((id, PluginSlot::MainView));
        let card = self.plugins.cards.get_mut(id)?;
        let manifest = &card.snapshot.manifest;
        let has_main_header = manifest.slots.contains(&PluginSlot::MainHeader);
        let hide_header = manifest
            .entries
            .rail
            .as_ref()
            .is_some_and(|entry| entry.hides_host_header());
        let title = manifest.name.clone();
        let content = has_main_header
            .then(|| {
                card.render_slot(
                    PluginSlot::MainHeader,
                    false,
                    workspace.as_deref(),
                    &self.state,
                    &self.thumbnails,
                    &self.plugins.right_panel_triggers,
                    &self.plugins.popover_triggers,
                    &mut tools,
                    window,
                    cx,
                )
            })
            .flatten();
        let toast = webview
            .then(|| self.toast_element(true, window, cx))
            .flatten();
        let palette = Palette::current(cx);
        let header = h_flex()
            .h(px(CHROME_TOP))
            .items_center()
            .flex_shrink_0()
            .border_b_1()
            .border_color(palette.hairline);
        if has_main_header || !hide_header || tools.is_some() {
            Some(
                header
                    .debug_selector(|| "plugin-main-header".into())
                    .when(toast.is_some(), |el| el.gap_3())
                    .when(
                        content.is_none() || toast.is_some() || tools.is_some(),
                        |el| el.pr_4(),
                    )
                    .child(match content {
                        Some(content) => v_flex()
                            .flex_1()
                            .min_w_0()
                            .max_h_full()
                            .overflow_hidden()
                            .child(content),
                        None if hide_header => v_flex().flex_1(),
                        None => v_flex()
                            .flex_1()
                            .min_w_0()
                            .pl_4()
                            .child(Label::new(title).truncate().text_sm().font_medium()),
                    })
                    .children(
                        toast.map(|toast| toast.debug_selector(|| "plugin-header-toast".into())),
                    )
                    .children(tools),
            )
        } else {
            toast.map(|toast| {
                header
                    .debug_selector(|| "plugin-toast-strip".into())
                    .px_4()
                    .justify_end()
                    .child(toast)
            })
        }
    }

    pub(in crate::ui) fn plugin_surface(
        &mut self,
        id: &str,
        slot: PluginSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let workspace = self.plugin_markdown_workspace();
        let palette = Palette::current(cx);
        let sidebar = slot == PluginSlot::LeftSidebar;
        let mounted = self.plugin_webview_target() == Some((id, slot));
        let card = self.plugins.cards.get_mut(id);
        let webview = card
            .as_ref()
            .is_some_and(|card| card.snapshot.manifest.webview_owns(slot));
        let fixed = webview || card.as_ref().is_some_and(|card| card.fixed_main(slot));
        let hide_header = slot == PluginSlot::CommandTab
            || slot == PluginSlot::MainView
                && card
                    .as_ref()
                    .and_then(|card| card.snapshot.manifest.entries.rail.as_ref())
                    .is_some_and(|entry| entry.hides_host_header());
        let content = if webview {
            let enabled = card.is_some_and(|card| card.snapshot.enabled);
            Some(if !enabled {
                Label::new("插件网页已停用")
                    .px_3()
                    .py_2()
                    .into_any_element()
            } else if !mounted {
                Label::new("网页正在其他槽位显示").p_3().into_any_element()
            } else {
                #[cfg(not(target_os = "macos"))]
                let content = Label::new("插件 WebView 仅在 macOS 上可用")
                    .px_3()
                    .py_2()
                    .into_any_element();
                #[cfg(target_os = "macos")]
                let content = if self.plugin_webview.borrow().failed() {
                    Label::new("插件网页无法加载，请重新打开主视图")
                        .px_3()
                        .py_2()
                        .into_any_element()
                } else {
                    let host = self.plugin_webview.clone();
                    let occluded = self.plugin_webview_occluded();
                    let view = cx.weak_entity();
                    let window_cx = window.to_async(cx);
                    let dispatch = std::rc::Rc::new(
                        move |plugin: String, generation, request, reply: PluginWebReply| {
                            let view = view.clone();
                            window_cx
                                .spawn(async move |cx| {
                                    let (sender, receiver) = tokio::sync::oneshot::channel();
                                    let _ = view.update(cx, |view, _| {
                                        if view
                                            .plugin_webview
                                            .borrow()
                                            .is_current(&plugin, generation)
                                        {
                                            if let Some(worker) = &view.plugins.worker {
                                                match request {
                                                    PluginWebRequest::Init => {
                                                        worker.webview_init(plugin, sender)
                                                    }
                                                    PluginWebRequest::Invoke(method, params) => {
                                                        worker.webview_rpc(
                                                            plugin, method, params, sender,
                                                        )
                                                    }
                                                }
                                            }
                                        }
                                    });
                                    reply(receiver.await.unwrap_or_else(|_| {
                                        Err(tether_plugins::RpcError::unavailable("插件后台不可用"))
                                    }));
                                })
                                .detach();
                        },
                    );
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, cx| {
                            let bounds = bounds.intersect(&window.content_mask().bounds);
                            if occluded {
                                window.paint_quad(gpui_kit::fill(bounds, palette.canvas_bg));
                            }
                            if let Some(gpui) = gpui_native_view(window) {
                                let cx = window.to_async(cx);
                                let redraw = std::rc::Rc::new(move || {
                                    cx.spawn(async |cx| {
                                        let _ = cx.update(|window, _| window.refresh());
                                    })
                                    .detach();
                                });
                                PluginWebViewHost::paint(
                                    &host, gpui, bounds, palette, occluded, dispatch, redraw,
                                );
                            }
                        },
                    )
                    .size_full()
                    .into_any_element()
                };
                content
            })
        } else {
            card.and_then(|card| {
                card.render_slot(
                    slot,
                    fixed,
                    workspace.as_deref(),
                    &self.state,
                    &self.thumbnails,
                    &self.plugins.right_panel_triggers,
                    &self.plugins.popover_triggers,
                    &mut None,
                    window,
                    cx,
                )
            })
        };
        // 原生 WebView 位于 GPUI 之上，提示需要独立的布局空间。
        let tab_toast = (mounted && slot == PluginSlot::CommandTab)
            .then(|| self.toast_element(true, window, cx))
            .flatten()
            .map(|toast| {
                h_flex()
                    .h(px(CHROME_TOP))
                    .flex_shrink_0()
                    .justify_end()
                    .pr_3()
                    .child(toast.debug_selector(|| "plugin-tab-toast".into()))
            });
        let content_id = if slot == PluginSlot::RightPanel {
            "plugin-panel-webview"
        } else if slot == PluginSlot::CommandTab {
            "plugin-command-tab"
        } else if sidebar {
            "plugin-sidebar-scroll"
        } else if webview {
            "plugin-main-webview"
        } else if fixed {
            "plugin-main-fixed"
        } else {
            "plugin-main-scroll"
        };
        let content = v_flex()
            .id(content_id)
            .debug_selector(move || content_id.into())
            .min_h_0()
            .flex_1()
            .when(!(webview || fixed && hide_header), |el| el.p_3())
            .when(fixed, |el| el.overflow_hidden())
            .when(!fixed, |el| el.overflow_y_scroll())
            .children(content);
        // Textarea/Input 可能消费按下事件，在捕获阶段归还原生焦点，网页槽位保留 WebKit 编辑。
        #[cfg(target_os = "macos")]
        let content = content.when(!webview, |el| {
            el.capture_any_mouse_down(|_, window, _| ensure_gpui_first_responder(window))
        });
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
                    // 左侧次级栏顶部为 macOS 红绿灯留出安全区，避免与插件标题重叠。
                    .child(div().h(px(CHROME_TOP)).flex_shrink_0())
            })
            .when(!sidebar, |el| el.flex_1().min_w_0())
            .children(tab_toast)
            .child(content)
    }

    pub(in crate::ui) fn sync_plugin_visibility(&mut self, panel: bool) {
        let worker = self.plugins.worker.as_ref();
        let mut visible = std::collections::BTreeSet::new();
        for (id, card) in self.plugins.cards.iter().filter(|(_, c)| c.rail_enabled()) {
            for &slot in &card.snapshot.manifest.slots {
                let show = match slot {
                    PluginSlot::CommandTab => {
                        self.view == View::Command
                            && self.plugins.active_command_tab.as_ref() == Some(id)
                    }
                    PluginSlot::RightPanel => {
                        panel
                            && (self.plugins.visible_panel_id() == Some(id.as_str())
                                || self.plugin_webview_target() == Some((id.as_str(), slot)))
                    }
                    PluginSlot::Popover => self
                        .plugins
                        .popover
                        .as_ref()
                        .is_some_and(|popover| &popover.plugin_id == id),
                    PluginSlot::SettingsSection => self.view == View::Settings,
                    PluginSlot::Modal => self
                        .plugins
                        .modal
                        .as_ref()
                        .is_some_and(|modal| &modal.plugin_id == id),
                    PluginSlot::MainView | PluginSlot::MainHeader => {
                        matches!(&self.view, View::Plugin(selected) if selected == id)
                    }
                    PluginSlot::LeftSidebar => {
                        matches!(&self.view, View::Plugin(selected) if selected == id)
                            && !self.show_sessions_in_sidebar
                            && self.plugins.sidebar_mode(id) == SidebarMode::Plugin
                    }
                };
                if show
                    && (!card.snapshot.manifest.webview_owns(slot)
                        || self.plugin_webview_target() == Some((id.as_str(), slot)))
                {
                    visible.insert((id.clone(), slot));
                }
            }
        }
        for (id, slot) in self.plugins.visible.difference(&visible) {
            if let Some(worker) = worker {
                worker.set_visible(id, *slot, false);
            }
            if *slot == PluginSlot::RightPanel
                && self.plugin_panel_open
                && self.plugins.inspector.is_some()
                && self.plugins.panel_plugin.as_ref() == Some(id)
            {
                continue;
            }
            if let Some(widgets) = self
                .plugins
                .cards
                .get_mut(id)
                .and_then(|card| card.widgets.get_mut(&Surface::Slot(*slot)))
            {
                widgets.questions.clear();
                widgets.message_disclosures.clear();
                widgets.timeline_views.clear();
            }
        }
        for (id, slot) in visible.difference(&self.plugins.visible) {
            if let Some(worker) = worker {
                worker.set_visible(id, *slot, true);
            }
        }
        if let Some(runtime) = &self.runtime {
            let mut sessions = std::collections::BTreeSet::new();
            for (id, slot) in &visible {
                if let Some(root) = self.plugins.cards[id].snapshot.views.get(slot) {
                    root.visit(&mut |node| {
                        if let tether_plugins::UiNode::ChatMessage(message) = node {
                            if let Some(source) = &message.source_turn {
                                if !message.collapsed.unwrap_or(false)
                                    && (message.process_groups.is_none()
                                        || message.changed_files.is_none())
                                {
                                    sessions.insert(source.session_id.clone());
                                }
                            }
                        }
                    });
                }
            }
            self.state.prepare_referenced_timelines(runtime, sessions);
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
        let session_tag = turn.is_none();
        let source = if session_tag {
            "session_tag"
        } else {
            "turn_annotation"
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
                    let id = SharedString::from(format!("{source}/{owner}/{}", item.id));
                    let mut chip = if session_tag {
                        let palette = Palette::current(cx);
                        let icon = item.icon.as_deref().and_then(plugin_icon);
                        let tooltip = item.tooltip.clone().unwrap_or_else(|| item.label.clone());
                        let selector = format!("session-tag:{session}:{owner}:{}", item.id);
                        let tag = if let Some(icon) = icon {
                            h_flex()
                                .size(px(19.))
                                .flex_shrink_0()
                                .items_center()
                                .justify_center()
                                .rounded(RADIUS_MICRO)
                                .child(
                                    Icon::new(icon).size(px(13.)).text_color(
                                        tone_color(item.tone.as_deref(), cx)
                                            .unwrap_or(palette.text_secondary),
                                    ),
                                )
                        } else {
                            crate::ui::pill(item.label.clone(), cx).max_w(px(84.))
                        };
                        tag.id(id.clone())
                            .debug_selector(move || selector.clone())
                            .tooltip(move |window, cx| {
                                let text = tooltip.clone();
                                Tooltip::element(move |_, _| Label::new(text.clone()))
                                    .max_w(px(320.))
                                    .build(window, cx)
                            })
                    } else {
                        crate::ui::pill(item.label.clone(), cx).id(id)
                    };
                    let Some(action) = item.action_id.clone() else {
                        return chip.into_any_element();
                    };
                    let owner = owner.clone();
                    let payload = item.payload.clone().unwrap_or(Value::Null);
                    if session_tag {
                        let palette = Palette::current(cx);
                        chip = chip.hover(move |style| style.bg(palette.hover()));
                    }
                    chip.cursor_pointer()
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
