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
    ModalSize, PluginSlot, PopoverSize, SurfaceMode,
};

use super::{
    icon_button, tone_color, InspectorState, PluginCard, PluginPopoverState, Surface,
    SurfaceSelection, TetherWindow,
};
use crate::{
    icons::AppIcon,
    ui::{
        palette::{tabular_numbers, Palette, RADIUS_CONTROL, RADIUS_DIALOG, RADIUS_MICRO},
        Edge, View, CHROME_TOP, GAP, MAIN_HEADER_BOTTOM, MIN_MAIN_WIDTH, RAIL_WIDTH, SIDEBAR_WIDTH,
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

pub(in crate::ui) const BUSINESS_POPOVER_WIDTH: f32 = 340.;

impl PluginCard {
    fn system_popover_width(&self) -> Pixels {
        px(match self.snapshot.manifest.popover_size {
            PopoverSize::Sm => 260.,
            PopoverSize::Md => 288.,
            PopoverSize::Lg => 340.,
        })
    }

    pub(super) fn popover_available(&self) -> bool {
        self.snapshot.enabled
            && (self.running() || self.snapshot.manifest.activation == ActivationMode::OnDemand)
    }
}

impl TetherWindow {
    // 同一个入口的可见性、RPC 打开和自动停靠必须基于同一份业务焦点。
    pub(super) fn context_action_allowed(
        &self,
        card: &PluginCard,
        action: &HeaderActionSpec,
    ) -> bool {
        self.action_allowed_in(card, action, &self.view)
    }

    pub(super) fn action_allowed_in(
        &self,
        card: &PluginCard,
        action: &HeaderActionSpec,
        view: &View,
    ) -> bool {
        if !card.popover_available() {
            return false;
        }
        let focus = self.file_context_in(&super::FileSource::Focus, view);
        let owner = match view {
            View::Plugin(id) => self.plugins.cards.get(id).filter(|c| c.snapshot.enabled),
            _ => None,
        };
        let accepts = owner
            .and_then(|c| c.snapshot.manifest.entries.rail.as_ref())
            .is_some_and(|rail| rail.context_actions);
        action.accepts_view(&card.snapshot.manifest, &focus.view, accepts)
            && action.requires.iter().all(|requirement| match requirement {
                ContextRequirement::Workspace => focus.workspace_id.is_some(),
                ContextRequirement::Session => focus.session_id.is_some(),
                ContextRequirement::Runners if *view == View::Command => {
                    self.state.runners.iter().any(|runner| runner.available)
                }
                ContextRequirement::Runners => owner
                    .and_then(|c| c.snapshot.view_context.as_ref())
                    .is_some_and(|focus| !focus.runner_ids.is_empty()),
            })
    }

    pub(in crate::ui) fn popover_can_dock(window: &Window, left_chrome: Pixels) -> bool {
        window.viewport_size().width
            >= left_chrome + px(BUSINESS_POPOVER_WIDTH + MIN_MAIN_WIDTH + GAP * 2.)
    }

    fn card_limit(&self, window: &Window) -> f32 {
        let room = if Self::popover_can_dock(window, self.left_chrome_width()) {
            window.viewport_size().width - self.left_chrome_width() - px(MIN_MAIN_WIDTH + GAP * 2.)
        } else {
            window.viewport_size().width - px(24.)
        };
        f32::from(room).clamp(260., 600.)
    }

    pub(in crate::ui) fn card_width(&self, window: &Window) -> Pixels {
        if let Some(drag) = self
            .shell_drag
            .as_ref()
            .filter(|d| matches!(d.edge, Edge::Card { .. }))
        {
            return px(drag.visual());
        }
        let preferred = self
            .plugins
            .right
            .popover
            .as_ref()
            .and_then(|p| self.plugins.card_widths.get(&p.plugin_id))
            .copied()
            .unwrap_or(px(BUSINESS_POPOVER_WIDTH));
        preferred
            .min(px(self.card_limit(window)))
            .min((window.viewport_size().width - px(24.)).max(px(0.)))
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
                            && action.auto_dock != Some(false)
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
        let owns_right = manifest.webview_owns(PluginSlot::RightPanel);
        if slot != PluginSlot::CommandTab
            && self.plugins.tabs(&self.view).active.as_deref() == Some(id)
            && manifest.webview_owns(PluginSlot::CommandTab)
        {
            self.plugins.tabs_mut(&self.view).active = None;
        }
        if slot != PluginSlot::RightPanel && owns_right {
            if self.persistent_panel_owner() == Some(id) {
                self.set_plugin_panel_open(false, cx);
                self.plugins.right.panel_plugin = None;
            }
            if self
                .plugins
                .right
                .inspector
                .as_ref()
                .map(|s| s.plugin_id.as_str())
                == Some(id)
            {
                self.dismiss_visible_panel(cx);
            }
        }
    }

    fn declarative_inspector(&self) -> bool {
        self.plugins
            .right
            .inspector
            .as_ref()
            .is_some_and(|inspector| {
                let id = &inspector.plugin_id;
                self.plugins.cards.get(id).is_some_and(|card| {
                    !card.snapshot.manifest.webview_owns(PluginSlot::RightPanel)
                })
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
            .tabs(&self.view)
            .active
            .as_deref()
            .filter(|id| owns(id, PluginSlot::CommandTab))
        {
            return Some((id, PluginSlot::CommandTab));
        }
        if let Some(id) = self
            .plugins
            .right
            .inspector
            .as_ref()
            .map(|s| s.plugin_id.as_str())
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
        if self.plugins.tabs(&self.view).active.is_none() {
            if let View::Plugin(id) = &self.view {
                return owns(id, PluginSlot::MainView).then_some((id, PluginSlot::MainView));
            }
        }
        None
    }

    #[cfg(target_os = "macos")]
    pub(in crate::ui) fn request_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.plugins.flushing
            || self.updater.phase != crate::updater::Phase::Ready
            || !self.updater.can_install()
        {
            return;
        }
        self.updater.phase = crate::updater::Phase::Installing;
        self.update_changed(cx);
        if self.can_close_window(window, cx) {
            window.remove_window();
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn can_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.plugins.flushing {
            return false;
        }
        if !self.plugin_webview.borrow().needs_flush(None) {
            return self.prepare_close(cx);
        }
        self.flush_before_leaving(None, window, cx);
        false
    }

    #[cfg(target_os = "macos")]
    fn prepare_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.updater.phase == crate::updater::Phase::Installing {
            if let Err(error) = self.updater.install() {
                self.updater.install_failed(error);
                self.update_changed(cx);
                return false;
            }
        }
        true
    }

    #[cfg(target_os = "macos")]
    fn flush_before_leaving(
        &mut self,
        next: Option<super::WebNavigation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((token, ack)) = self.plugin_webview.borrow_mut().begin_flush() else {
            return;
        };
        let installing = self.updater.phase == crate::updater::Phase::Installing;
        self.plugins.flushing = true;
        let timeout = cx
            .background_executor()
            .timer(std::time::Duration::from_secs(3));
        cx.spawn_in(window, async move |view, cx| {
            let confirmed = tokio::select! {
                result = ack => result.unwrap_or(false),
                _ = timeout => false,
            };
            let _ = view.update_in(cx, |view, window, cx| {
                view.plugins.flushing = false;
                let ok = view
                    .plugin_webview
                    .borrow_mut()
                    .finish_flush(token, confirmed);
                let result = if ok {
                    if let Some(next) = next {
                        next.restore(view, cx);
                        view.sync_plugin_webview(window, cx);
                    } else if (!installing
                        || view.updater.phase == crate::updater::Phase::Installing)
                        && view.prepare_close(cx)
                    {
                        window.remove_window();
                    }
                    Ok(serde_json::json!({}))
                } else {
                    if installing && view.updater.phase == crate::updater::Phase::Installing {
                        view.updater.install_failed(crate::updater::Error::Draft);
                        view.update_changed(cx);
                    }
                    let message = "草稿同步未确认，已保留编辑页面，请重试";
                    view.toast(super::ToastKind::Warning, message, cx);
                    Err(tether_plugins::RpcError::unavailable(message))
                };
                if let Some(reply) = view.plugins.flush_reply.take() {
                    let _ = reply.send(result);
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(target_os = "macos")]
    pub(in crate::ui) fn sync_plugin_webview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        // 同一页面跨槽位只变布局，不撤销文件授权。待确认时始终呈现原挂载。
        let navigation_changed = self
            .plugins
            .mounted_web
            .as_ref()
            .is_none_or(|m| !m.matches(self));
        if self.plugins.flushing || self.plugin_webview.borrow().needs_flush(page.as_ref()) {
            let next = (!self.plugins.flushing).then(|| super::WebNavigation::capture(self));
            if navigation_changed {
                if let Some(mounted) = self.plugins.mounted_web.clone() {
                    mounted.restore(self, cx);
                }
            }
            if next.is_some() {
                self.flush_before_leaving(next, window, cx);
            }
            return;
        }
        // 同一页面迁移槽位或标签变化时也要更新草稿恢复点。
        if page.is_none() {
            self.plugins.mounted_web = None;
        } else if navigation_changed {
            self.plugins.mounted_web = Some(super::WebNavigation::capture(self));
        }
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
            || self.open_overlays.iter().any(|key| {
                !panel || !matches!(key.as_str(), "plugin-right-panel" | "plugin-system-popover")
            })
            || self
                .shell_drag
                .as_ref()
                .is_some_and(|drag| drag.edge == Edge::Sidebar)
            || self.model_picker.is_some()
            || (self.view == View::Command && self.slash_composer.is_open())
            || self.open_session_menu.is_some()
            || self.open_workspace_menu.is_some()
            || self.open_workspace_group_menu.is_some()
    }

    fn active_tab_card_entry(&self) -> Option<(&str, &str)> {
        let id = self.plugins.tabs(&self.view).active.as_deref()?;
        let entry = self.plugins.tabs(&self.view).entries.get(id)?;
        let card = self.plugins.cards.get(id)?;
        let action = card
            .snapshot
            .manifest
            .entries
            .header_actions
            .iter()
            .find(|a| &a.id == entry)?;
        (action.surfaces.as_ref()?.contains(&SurfaceMode::Card)
            && self.context_action_allowed(card, action))
        .then_some((id, entry))
    }

    pub(in crate::ui) fn plugin_header_actions(
        &self,
        placement: HeaderActionPlacement,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let system = placement == HeaderActionPlacement::System;
        let tab_card = self.active_tab_card_entry();
        let buttons: Vec<_> = self
            .plugins
            .cards
            .values()
            .filter(|card| card.popover_available())
            .flat_map(|card| {
                let manifest = &card.snapshot.manifest;
                let plugin = &manifest.id;
                let own_view = matches!(&self.view, View::Plugin(owner) if owner == plugin);
                let hidden = manifest
                    .entries
                    .rail
                    .as_ref()
                    .is_some_and(|rail| rail.hides_host_header());
                manifest
                    .entries
                    .header_actions
                    .iter()
                    .filter(move |action| {
                        if action.placement != placement
                            || !self.context_action_allowed(card, action)
                        {
                            return false;
                        }
                        if system || !own_view {
                            return true;
                        }
                        if hidden && !manifest.slots.contains(&PluginSlot::HeaderTools) {
                            return false;
                        }
                        // 自绘入口与清单共用动作 ID。其他插件的同名工具仍独立展示。
                        let mut custom = false;
                        if let Some(tools) = card.snapshot.views.get(&PluginSlot::HeaderTools) {
                            use tether_plugins::UiNode;
                            tools.visit(&mut |node| {
                                custom |= matches!(
                                    node,
                                    UiNode::Button { action_id: Some(id), .. }
                                        | UiNode::Box { action_id: Some(id), .. }
                                        if *id == action.id
                                );
                            });
                        }
                        !custom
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
                        // action 入口由插件自行决定形态。按下时保留业务浮卡，供点击后的状态查询使用。
                        let card_trigger = popover
                            || action
                                .surfaces
                                .as_ref()
                                .is_some_and(|modes| modes.contains(&SurfaceMode::Card));
                        let return_to_card =
                            popover && !system && tab_card == Some((plugin.as_str(), id.as_str()));
                        let selected = return_to_card
                            || self.popover_layer(system).is_some_and(|popover| {
                                popover.plugin_id == plugin && popover.action_id == id
                            })
                            || (!system
                                && self.right_surface().is_some_and(|s| {
                                    s.plugin_id == plugin && s.entry_id.as_ref() == Some(&id)
                                }));
                        let sticky = action.surfaces.as_ref().and_then(|modes| {
                            if system || !popover || return_to_card {
                                return None;
                            }
                            let preferred = self.right_surface().map(|s| s.mode).or_else(|| {
                                self.plugins
                                    .right
                                    .views
                                    .get(&self.view)
                                    .map(|s| s.preferred_mode)
                            })?;
                            modes
                                .contains(&preferred)
                                .then_some((preferred, action.surface_slot(preferred)))
                        });
                        let state = card.snapshot.header_badges.get(&id);
                        let header_badge = badge(state, cx).map(|badge| {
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
                            .tooltip(
                                state
                                    .and_then(|s| s.tooltip.as_ref())
                                    .unwrap_or(&action.label)
                                    .clone(),
                            )
                            .accessibility_label(action.label.clone())
                            .on_click(cx.listener(move |view, _, window, cx| {
                                if let Some((mode, slot)) = sticky {
                                    let command = super::rpc::SurfaceCommand::Set(
                                        tether_plugins::SetSurfaceParams {
                                            entry_id: Some(id.clone()),
                                            open: !selected,
                                            mode: Some(mode),
                                        },
                                    );
                                    match view.apply_surface(&plugin, command, window, cx) {
                                        Ok(()) if !selected => view.plugin_action(
                                            &plugin,
                                            &id,
                                            Value::Null,
                                            ("header_action", Some(slot)),
                                            |_| {},
                                            cx,
                                        ),
                                        Err(e) => {
                                            view.toast(super::ToastKind::Warning, e.message, cx)
                                        }
                                        _ => {}
                                    }
                                } else {
                                    view.activate_plugin_header_action(
                                        &plugin, &id, popover, window, cx,
                                    );
                                }
                            }));
                        div()
                            .relative()
                            .child(button)
                            .children(header_badge)
                            .children(card_trigger.then(|| self.plugin_popover_trigger(system)))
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
        // 标签占用会话区时，仅保留该入口已有的浮卡胶囊，不显示发送提示。
        let tab = if self.plugins.tabs(&self.view).active.is_some() {
            Some(self.active_tab_card_entry()?)
        } else {
            None
        };
        let items: Vec<_> = self
            .plugins
            .cards
            .values()
            .filter(|card| {
                card.running()
                    && card.snapshot.manifest.entries.composer_footer
                    && tab.is_none_or(|(id, _)| card.snapshot.manifest.id == id)
            })
            .flat_map(|card| {
                let manifest = &card.snapshot.manifest;
                card.snapshot
                    .status_items
                    .iter()
                    .filter(move |item| {
                        if let Some((_, entry)) = tab {
                            return item
                                .action_id
                                .as_deref()
                                .is_some_and(|id| id == entry || item.popover_trigger);
                        }
                        manifest
                            .entries
                            .header_actions
                            .iter()
                            .find(|a| Some(&a.id) == item.action_id.as_ref())
                            .is_none_or(|action| self.context_action_allowed(card, action))
                    })
                    .map(move |item| {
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
                            .children(trigger.then(|| self.plugin_popover_trigger(false)))
                    })
            })
            .collect();
        let mut available = window.viewport_size().width - self.left_chrome_width();
        if self.plugin_panel_visible(window) {
            available -= self.right_panel_width(window) + px(GAP);
        } else if self
            .plugins
            .right
            .popover
            .as_ref()
            .is_some_and(|p| p.docked)
        {
            available -= self.card_width(window) + px(GAP * 2.);
        }
        let show_hint = tab.is_none() && available >= px(MIN_MAIN_WIDTH);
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

    fn popover_layer(&self, system: bool) -> Option<&PluginPopoverState> {
        if system {
            self.plugins.right.system_popover.as_ref()
        } else {
            self.plugins.right.popover.as_ref()
        }
    }

    fn plugin_popover_trigger(&self, system: bool) -> impl IntoElement {
        let triggers = if system {
            self.plugins.system_triggers.clone()
        } else {
            self.plugins.popover_triggers.clone()
        };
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
        window: &mut Window,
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let system = self
            .plugins
            .cards
            .get(plugin)
            .and_then(|c| {
                c.snapshot
                    .manifest
                    .entries
                    .header_actions
                    .iter()
                    .find(|a| a.id == action_id)
            })
            .is_some_and(Self::overlay_only);
        if self
            .popover_layer(system)
            .is_some_and(|p| p.plugin_id == plugin && p.action_id == action_id)
        {
            if system {
                self.close_system_popover(cx);
            } else {
                self.dismiss_plugin_popover(cx);
            }
            return false;
        }
        // 顶栏和匹配入口的底栏胶囊都走 RPC 的迁移路径，避免浮卡叠在活动标签上。
        if !system && self.active_tab_card_entry() == Some((plugin, action_id)) {
            let command = super::rpc::SurfaceCommand::Set(tether_plugins::SetSurfaceParams {
                entry_id: Some(action_id.into()),
                mode: Some(SurfaceMode::Card),
                open: true,
            });
            return match self.apply_surface(plugin, command, window, cx) {
                Ok(()) => true,
                Err(error) => {
                    self.toast(super::ToastKind::Warning, error.message, cx);
                    false
                }
            };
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
            .find(|action| {
                action.id == action_id
                    && action
                        .surface_modes(&card.snapshot.manifest.slots)
                        .contains(&SurfaceMode::Card)
            })
        else {
            return false;
        };
        if !self.context_action_allowed(card, action) {
            return false;
        }
        let system = Self::overlay_only(action);
        if self
            .popover_layer(system)
            .is_some_and(|p| p.plugin_id == plugin && p.action_id == action_id)
        {
            return true;
        }
        let docked = !system && Self::popover_can_dock(window, self.left_chrome_width());
        let popover = PluginPopoverState {
            plugin_id: plugin.into(),
            action_id: action_id.into(),
            docked,
        };
        if system {
            self.plugins.right.system_popover = Some(popover);
            self.set_overlay_open("plugin-system-popover", true, cx);
        } else {
            self.plugins.right.inspector = None;
            self.set_plugin_panel_open(false, cx);
            let state = self
                .plugins
                .right
                .views
                .entry(self.view.clone())
                .or_default();
            state.auto_open_suppressed = false;
            state.last_entry = Some((plugin.into(), action_id.into()));
            state.preferred_mode = SurfaceMode::Card;
            state.active = Some(SurfaceSelection {
                plugin_id: plugin.into(),
                entry_id: Some(action_id.into()),
                mode: SurfaceMode::Card,
            });
            self.plugins.right.popover = Some(popover);
            self.set_overlay_open("plugin-popover", !docked, cx);
        }
        cx.notify();
        true
    }

    pub(in crate::ui) fn close_system_popover(&mut self, cx: &mut Context<Self>) -> bool {
        if self.plugins.right.system_popover.take().is_none() {
            return false;
        }
        self.set_overlay_open("plugin-system-popover", false, cx);
        cx.notify();
        true
    }

    pub(super) fn dismiss_plugin_popover(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.close_plugin_popover(cx) {
            return false;
        }
        self.plugins
            .right
            .views
            .entry(self.view.clone())
            .or_default()
            .auto_open_suppressed = true;
        true
    }

    pub(in crate::ui) fn close_plugin_popover(&mut self, cx: &mut Context<Self>) -> bool {
        if self.plugins.right.popover.take().is_none() {
            return false;
        }
        self.plugins
            .right
            .views
            .entry(self.view.clone())
            .or_default()
            .active = None;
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
            if self.promoted_modal.is_some() && self.surface_morph.reset {
                std::time::Duration::ZERO
            } else {
                cx.theme().motion_tokens().duration_normal
            },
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
        let full_bounds = super::motion::full_modal_bounds(viewport);
        let morphing = live
            && self.promoted_modal.is_some()
            && !self.panel_open()
            && self.surface_morph.active();
        let width = match modal.size {
            ModalSize::Sm => px(420.),
            ModalSize::Md => px(540.),
            ModalSize::Lg => px(680.),
            ModalSize::Full => full_bounds.size.width,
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
            None,
            &mut None,
            window,
            cx,
        );
        let content = content.or_else(|| {
            self.surface_morph
                .preview(&modal.plugin_id, PluginSlot::Modal)
                .map(|root| super::surface_preview(root, cx))
        });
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
                                .when(live && self.promoted_modal.is_some(), |el| {
                                    el.child(self.surface_morph.record(0.))
                                })
                                .role(Role::Dialog)
                                .aria_label(modal.title.clone())
                                .w(width)
                                .max_w_full()
                                .map(|el| {
                                    if full {
                                        el.h(full_bounds.size.height)
                                    } else {
                                        el.max_h(viewport.height * 0.82)
                                    }
                                })
                                .overflow_hidden()
                                .rounded(RADIUS_DIALOG)
                                .bg(palette.surface_bg)
                                .relative()
                                .top(px(12. * (1. - progress)))
                                .when(morphing, |el| {
                                    let shell = self.surface_morph.geometry;
                                    el.absolute()
                                        .left(shell.bounds.left())
                                        .top(shell.bounds.top())
                                        .w(shell.bounds.size.width)
                                        .h(shell.bounds.size.height)
                                        .rounded(px(shell.radius))
                                })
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
                                        .when(morphing, |body| {
                                            body.opacity(self.surface_morph.content_opacity())
                                        })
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
                            if morphing { 1. } else { progress },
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

    pub(in crate::ui) fn presented_surface(
        &self,
    ) -> Option<(
        std::sync::Arc<tether_plugins::PluginSnapshot>,
        String,
        SurfaceMode,
    )> {
        // 回到指挥台时可能同时恢复另一个持久右栏。只让刚升格的前台标签
        // 接续其来源动画，不改变 right_surface 对右栏、Inspector 的优先级。
        if self.plugins.right.inspector.is_none()
            && self.plugin_panel_open
            && self.shell_drag.is_none()
        {
            if let Some(id) = self
                .plugins
                .tabs(&self.view)
                .active
                .as_ref()
                .filter(|id| self.persistent_panel_owner() != Some(id.as_str()))
            {
                if let Some(entry) = self
                    .plugins
                    .tabs(&self.view)
                    .entries
                    .get(id)
                    .filter(|entry| self.surface_morph.tracks_tab(id, entry))
                {
                    return Some((
                        self.plugins.cards.get(id)?.snapshot.clone(),
                        entry.clone(),
                        SurfaceMode::Tab,
                    ));
                }
            }
        }
        let surface = self.right_surface()?;
        let snapshot = self.plugins.cards.get(&surface.plugin_id)?.snapshot.clone();
        let entry = match surface.entry_id {
            Some(id) => id,
            None if surface.mode == SurfaceMode::Panel => String::new(),
            None => return None,
        };
        Some((snapshot, entry, surface.mode))
    }

    pub(super) fn right_surface(&self) -> Option<SurfaceSelection> {
        if let Some(source) = &self.promoted_modal {
            return Some(SurfaceSelection {
                plugin_id: self.plugins.modal.as_ref()?.plugin_id.clone(),
                entry_id: Some(source.entry.clone()),
                mode: SurfaceMode::Tab,
            });
        }
        let right = &self.plugins.right;
        if let Some(inspector) = &right.inspector {
            return Some(SurfaceSelection {
                plugin_id: inspector.plugin_id.clone(),
                entry_id: inspector.entry_id.clone(),
                mode: SurfaceMode::Panel,
            });
        }
        if let Some(owner) = self.persistent_panel_owner() {
            let active = right.views.get(&self.view).and_then(|s| s.active.as_ref());
            return Some(SurfaceSelection {
                plugin_id: owner.into(),
                entry_id: active
                    .filter(|s| s.mode == SurfaceMode::Panel && s.plugin_id == owner)
                    .and_then(|s| s.entry_id.clone()),
                mode: SurfaceMode::Panel,
            });
        }
        if let Some(p) = &right.popover {
            return Some(SurfaceSelection {
                plugin_id: p.plugin_id.clone(),
                entry_id: Some(p.action_id.clone()),
                mode: SurfaceMode::Card,
            });
        }
        self.plugins
            .tabs(&self.view)
            .active
            .as_ref()
            .map(|id| SurfaceSelection {
                plugin_id: id.clone(),
                entry_id: self.plugins.tabs(&self.view).entries.get(id).cloned(),
                mode: SurfaceMode::Tab,
            })
    }

    pub(in crate::ui) fn switch_view_panel(&mut self, view: &View, cx: &mut Context<Self>) {
        if let Some(owner) = self.persistent_panel_owner().map(str::to_owned) {
            let slot = self
                .plugins
                .right
                .views
                .entry(self.view.clone())
                .or_default();
            slot.active.get_or_insert(SurfaceSelection {
                plugin_id: owner,
                entry_id: None,
                mode: SurfaceMode::Panel,
            });
        }
        self.plugins.right.inspector = None;
        self.plugins.right.popover = None;
        self.set_overlay_open("plugin-popover", false, cx);
        self.close_system_popover(cx);
        self.plugin_panel_open = false;
        self.plugins.right.panel_plugin = None;
        self.plugins.exiting_panel = None;
        self.set_overlay_open("plugin-right-panel", false, cx);
        let Some(active) = self
            .plugins
            .right
            .views
            .get(view)
            .and_then(|s| s.active.as_ref())
        else {
            return;
        };
        let id = &active.plugin_id;
        if let Some(key) = &active.entry_id {
            let Some(card) = self.plugins.cards.get(id) else {
                return;
            };
            let m = &card.snapshot.manifest;
            let Some(entry) = m.entries.header_actions.iter().find(|a| &a.id == key) else {
                return;
            };
            if !entry.surface_modes(&m.slots).contains(&active.mode)
                || !self.action_allowed_in(card, entry, view)
            {
                return;
            }
            if active.mode == SurfaceMode::Card
                && entry.explicit()
                && self.plugins.tabs(view).active.is_none()
            {
                self.plugins.right.popover = Some(PluginPopoverState {
                    plugin_id: id.clone(),
                    action_id: key.clone(),
                    docked: false,
                });
            }
        }
        if active.mode == SurfaceMode::Panel
            && self.plugins.right_panel_allowed(id, view)
            && !(self.plugins.tabs(view).active.as_ref() == Some(id)
                && self.plugins.cards[id]
                    .snapshot
                    .manifest
                    .webview_owns(PluginSlot::CommandTab))
        {
            self.plugins.right.panel_plugin = Some(id.clone());
            self.plugin_panel_open = true;
        }
    }

    pub(in crate::ui) fn validate_right_surface(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let valid = |plugin: &str, entry: &str, mode| {
            self.plugins.cards.get(plugin).is_some_and(|c| {
                let m = &c.snapshot.manifest;
                m.entries.header_actions.iter().any(|a| {
                    a.id == entry
                        && a.surface_modes(&m.slots).contains(&mode)
                        && self.context_action_allowed(c, a)
                })
            })
        };
        let invalid_panel = self.plugin_panel_open
            && self
                .plugins
                .right
                .views
                .get(&self.view)
                .and_then(|v| v.active.as_ref())
                .is_some_and(|s| {
                    s.entry_id
                        .as_deref()
                        .is_some_and(|id| !valid(&s.plugin_id, id, s.mode))
                });
        let invalid_inspector = self.plugins.right.inspector.as_ref().is_some_and(|s| {
            s.entry_id
                .as_deref()
                .is_some_and(|id| !valid(&s.plugin_id, id, SurfaceMode::Panel))
        });
        let invalid_system = self
            .plugins
            .right
            .system_popover
            .as_ref()
            .is_some_and(|p| !valid(&p.plugin_id, &p.action_id, SurfaceMode::Card));
        if self.promoted_modal.as_ref().is_some_and(|source| {
            self.view != source.view
                || self
                    .plugins
                    .modal
                    .as_ref()
                    .is_none_or(|modal| !valid(&modal.plugin_id, &source.entry, SurfaceMode::Tab))
        }) {
            self.promoted_modal = None;
            self.close_plugin_modal(window, cx);
        }
        if invalid_panel {
            self.set_plugin_panel_open(false, cx);
        }
        if invalid_inspector {
            self.dismiss_visible_panel(cx);
        }
        if invalid_system {
            self.close_system_popover(cx);
        }
    }

    pub(in crate::ui) fn panel_open(&self) -> bool {
        self.plugins.right.inspector.is_some() || self.plugin_panel_open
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
        self.plugins.right.inspector = (!reuse).then_some(InspectorState {
            plugin_id: plugin,
            entry_id: None,
        });
        cx.notify();
    }

    pub(in crate::ui) fn dismiss_visible_panel(&mut self, cx: &mut Context<Self>) -> bool {
        if self.plugins.right.inspector.take().is_some() {
            if self.plugin_panel_open {
                let restore = self
                    .plugins
                    .persistent_panel_target(&self.view)
                    .is_some_and(|id| {
                        let card = &self.plugins.cards[id];
                        let manifest = &card.snapshot.manifest;
                        let conflict = match self.plugins.tabs(&self.view).active.as_deref() {
                            Some(tab) => tab == id && manifest.webview_owns(PluginSlot::CommandTab),
                            None => {
                                matches!(&self.view,View::Plugin(owner) if owner==id)
                                    && manifest.webview_owns(PluginSlot::MainView)
                            }
                        };
                        card.snapshot.enabled
                            && !(conflict && manifest.webview_owns(PluginSlot::RightPanel))
                    });
                if !restore {
                    self.plugin_panel_open = false;
                    self.plugins.right.panel_plugin = None;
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
        } else if self.plugins.right.inspector.is_some() {
            self.plugins.exiting_panel = None;
        } else if cx.reduce_motion() {
            self.set_overlay_open("plugin-right-panel", false, cx);
            self.plugins.exiting_panel = None;
        } else if self.plugin_panel_open {
            self.plugins.exiting_panel = self.plugins.right.panel_plugin.clone();
        }
        let changed = self.plugin_panel_open != open;
        let owner = self
            .plugins
            .persistent_panel_target(&self.view)
            .map(str::to_owned);
        let state = self
            .plugins
            .right
            .views
            .entry(self.view.clone())
            .or_default();
        if open {
            state.active = owner.map(|plugin_id| SurfaceSelection {
                plugin_id,
                entry_id: None,
                mode: SurfaceMode::Panel,
            });
            state.preferred_mode = SurfaceMode::Panel;
        } else if changed {
            state.active = None;
            state.auto_open_suppressed = true;
        }
        self.plugin_panel_open = open;
        cx.notify();
        changed
    }

    pub(in crate::ui) fn auto_open_plugin_popover(
        &mut self,
        panel_visible: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.right.popover.as_ref().is_some_and(|p| {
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
                                && !Self::overlay_only(a)
                                && self.context_action_allowed(card, a)
                        })
            })
        }) {
            self.close_plugin_popover(cx);
        }
        let left_chrome = if self.automatic_popovers().next().is_some() {
            self.left_chrome_width()
        } else {
            px(RAIL_WIDTH + SIDEBAR_WIDTH + GAP)
        };
        let dockable = Self::popover_can_dock(window, left_chrome);
        // 旧 v3 将窗口重新拉宽视作恢复所有视图自动展开的显式操作。
        if self.plugins.right.was_dockable.replace(dockable) == Some(false) && dockable {
            for state in self.plugins.right.views.values_mut() {
                state.auto_open_suppressed = false;
            }
        }
        let tab_active = self.plugins.tabs(&self.view).active.is_some();
        let state = self
            .plugins
            .right
            .views
            .entry(self.view.clone())
            .or_default();
        if !dockable
            || self.plugins.right.popover.is_some()
            || state.auto_open_suppressed
            || tab_active
            || panel_visible
            || self.plugins.dialog.is_some()
            || self.plugins.modal.is_some()
        {
            return;
        }

        let remembered = state.last_entry.clone();
        let remembered = remembered.as_ref();
        // 同优先级保留插件 ID 和清单顺序。首次进入主视图先展示它自己的私有浮卡。
        let preferred = self.automatic_popovers().min_by_key(|(plugin, action)| {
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

    fn promoted_entry(&self, mode: SurfaceMode) -> Option<String> {
        let active = self.right_surface()?;
        let card = self.plugins.cards.get(&active.plugin_id)?;
        let entry = card
            .snapshot
            .manifest
            .entries
            .header_actions
            .iter()
            .find(|a| Some(&a.id) == active.entry_id.as_ref())?;
        (entry.surfaces.as_ref()?.contains(&mode) && self.context_action_allowed(card, entry))
            .then(|| entry.id.clone())
    }

    pub(in crate::ui) fn entry_expands_in_modal(&self, plugin: &str, entry: &str) -> bool {
        self.plugins.cards.get(plugin).is_some_and(|card| {
            card.snapshot
                .manifest
                .entries
                .header_actions
                .iter()
                .any(|a| a.id == entry && a.surface_slot(SurfaceMode::Tab) == PluginSlot::Modal)
        })
    }

    pub(in crate::ui) fn inspector_expands_in_modal(&self, plugin: &str) -> bool {
        !self.plugins.accepts_tabs(&self.view)
            && self
                .plugins
                .right
                .inspector
                .as_ref()
                .is_some_and(|i| i.plugin_id == plugin)
            && self.plugins.cards.get(plugin).is_some_and(|card| {
                let manifest = &card.snapshot.manifest;
                manifest.slots.contains(&PluginSlot::Modal)
                    && !manifest.webview_owns(PluginSlot::CommandTab)
            })
    }

    pub(in crate::ui) fn fused_panel(&self) -> bool {
        self.plugins
            .visible_panel_id()
            .or(self.plugins.exiting_panel.as_deref())
            .and_then(|id| self.plugins.cards.get(id))
            .is_some_and(|c| !c.snapshot.manifest.panel_header)
    }

    pub(in crate::ui) fn panel_edge(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let plugin = self.plugins.visible_panel_id()?.to_owned();
        let edge = Edge::Panel {
            docked: self.effective_right_panel_mode(window) == crate::ui::RightPanelMode::Docked,
            plugin,
            tab: self.promoted_entry(SurfaceMode::Tab),
            limit: self.panel_limit(window),
        };
        Some(
            self.edge_handle(edge, window, cx)
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(GAP + 5.))
                .pr(px(5.))
                .occlude(),
        )
    }

    pub(super) fn surface_handle(
        &self,
        mode: SurfaceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        Some(self.edge_handle(self.morph_edge(mode)?, window, cx))
    }

    fn morph_edge(&self, from: SurfaceMode) -> Option<Edge> {
        use SurfaceMode::{Card, Panel, Tab};
        let active = self.right_surface().filter(|s| s.mode == from)?;
        let targets: &[SurfaceMode] = match from {
            Card => &[Panel, Tab],
            Panel => &[Card],
            Tab => return None,
        };
        let (entry, to) = targets
            .iter()
            .find_map(|&to| self.promoted_entry(to).map(|entry| (entry, to)))?;
        Some(Edge::Morph {
            plugin: active.plugin_id,
            entry,
            from,
            to,
        })
    }

    pub(in crate::ui) fn drag_valid(&self, edge: &Edge) -> bool {
        match edge {
            Edge::Sidebar => self.has_sidebar() && !self.sidebar_hidden(),
            Edge::Card {
                plugin, entry, tab, ..
            } => {
                self.plugins
                    .right
                    .popover
                    .as_ref()
                    .is_some_and(|p| p.plugin_id == *plugin && p.action_id == *entry)
                    && tab == &self.promoted_entry(SurfaceMode::Tab)
            }
            Edge::Panel { plugin, tab, .. } => {
                self.panel_open()
                    && self.plugins.visible_panel_id() == Some(plugin.as_str())
                    && self.plugins.right_panel_available(plugin)
                    && tab == &self.promoted_entry(SurfaceMode::Tab)
            }
            Edge::Morph { from, .. } => self.morph_edge(*from).as_ref() == Some(edge),
        }
    }

    pub(in crate::ui) fn finish_shell_drag(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.button != MouseButton::Left {
            return;
        }
        let Some(mut drag) = self.shell_drag.take() else {
            return;
        };
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
        if !self.drag_valid(&drag.edge) {
            return;
        }
        // 终止事件若丢了坐标，保留捕获阶段最后一次左键拖动的位移。
        // 正常松手仍按最终落点计算，支持快速拖动及越过阈值后回撤。
        if event.position != Point::default() {
            drag.update(event.position);
        }
        let double = drag.double_click && event.click_count == 2;
        let armed = drag.armed();
        let width = drag.initial + drag.delta;
        let (plugin, entry, mode) = match drag.edge {
            Edge::Sidebar => {
                if double {
                    self.sidebar_width = SIDEBAR_WIDTH - GAP;
                } else if armed {
                    self.toggle_sidebar(cx);
                } else {
                    self.sidebar_width = width.clamp(200., 400.);
                }
                return;
            }
            Edge::Card {
                plugin, limit, tab, ..
            } => {
                if double {
                    self.plugins.card_widths.remove(&plugin);
                    return;
                }
                if !armed {
                    self.plugins
                        .card_widths
                        .insert(plugin, px(width.clamp(260., limit)));
                    return;
                }
                let Some(entry) = tab else {
                    return;
                };
                (plugin, entry, SurfaceMode::Tab)
            }
            Edge::Panel {
                plugin, limit, tab, ..
            } => {
                if double {
                    self.plugins.panel_widths.remove(&plugin);
                    return;
                }
                if !armed {
                    self.plugins
                        .panel_widths
                        .insert(plugin, px(width.clamp(260., limit)));
                    return;
                }
                let Some(key) = tab else { return };
                if self.inspector_expands_in_modal(&plugin)
                    && !self.entry_expands_in_modal(&plugin, &key)
                {
                    match self.open_plugin_modal(plugin, None, ModalSize::Full, window, cx) {
                        Ok(()) => {
                            self.dismiss_visible_panel(cx);
                        }
                        Err(error) => self.toast(super::ToastKind::Warning, error.message, cx),
                    }
                    return;
                }
                (plugin, key, SurfaceMode::Tab)
            }
            Edge::Morph {
                plugin, entry, to, ..
            } if armed || double => (plugin, entry, to),
            _ => return,
        };
        let command = super::rpc::SurfaceCommand::Set(tether_plugins::SetSurfaceParams {
            entry_id: Some(entry),
            open: true,
            mode: Some(mode),
        });
        if let Err(error) = self.apply_surface(&plugin, command, window, cx) {
            self.toast(super::ToastKind::Warning, error.message, cx);
        }
    }

    pub(in crate::ui) fn plugin_popover(
        &mut self,
        system: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(bool, Stateful<Div>)> {
        let popover = self.popover_layer(system)?;
        let plugin = popover.plugin_id.clone();
        let action_id = popover.action_id.clone();
        let width = if system {
            self.plugins.cards.get(&plugin)?.system_popover_width()
        } else {
            self.card_width(window)
        };
        let overlay_id = if system {
            "plugin-system-popover"
        } else {
            "plugin-popover"
        };
        let docked = !system && Self::popover_can_dock(window, self.left_chrome_width());
        let progressive = !system && self.morph_edge(SurfaceMode::Card).is_some();
        let sample = super::motion::presence(
            if system {
                "plugin-system-popover-layer"
            } else {
                "plugin-popover-layer"
            },
            !docked,
            if docked || !system && self.surface_morph.reset {
                std::time::Duration::ZERO
            } else {
                std::time::Duration::from_millis(150)
            },
            window,
            cx,
        );
        self.set_overlay_open(overlay_id, !docked, cx);
        if !system {
            self.plugins.right.popover.as_mut()?.docked = docked;
        }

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
            if system {
                &self.plugins.system_triggers
            } else {
                &self.plugins.popover_triggers
            },
            None,
            &mut None,
            window,
            cx,
        );
        let morphing = !system && self.surface_morph.active();
        let content = content.or_else(|| {
            self.surface_morph
                .preview(&plugin, PluginSlot::Popover)
                .map(|root| super::surface_preview(root, cx))
        });
        // 悬浮与停靠共用主岛内沿，跨过 1px 描边后再留出间距。
        let inset = px(GAP * 2. + 1.);
        let top = px(MAIN_HEADER_BOTTOM + GAP);
        let progress = if docked { 1. } else { sample.progress };
        let viewport = window.viewport_size();
        let height = (viewport.height - top - inset)
            .min(px(if docked { 560. } else { 480. }))
            .max(px(0.));
        let triggers = if system {
            self.plugins.system_triggers.clone()
        } else {
            self.plugins.popover_triggers.clone()
        };
        let other_triggers = if system {
            self.plugins.popover_triggers.clone()
        } else {
            self.plugins.system_triggers.clone()
        };
        let separate = system && self.plugins.right.popover.is_some();
        let show_header = card.snapshot.manifest.popover_header;
        let scroll = card
            .widgets
            .get(&Surface::Slot(PluginSlot::Popover))
            .map(|widgets| widgets.outer_scroll.clone());
        let handle = (!system)
            .then(|| self.surface_handle(SurfaceMode::Card, window, cx))
            .flatten();
        let fixed_height =
            px(2. + if show_header { 32. } else { 0. } + if handle.is_some() { 18. } else { 0. });
        let resize = (!system).then(|| {
            self.edge_handle(
                Edge::Card {
                    plugin: plugin.clone(),
                    entry: action_id.clone(),
                    limit: self.card_limit(window),
                    tab: self.promoted_entry(SurfaceMode::Tab),
                },
                window,
                cx,
            )
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(9.))
            .occlude()
        });
        let measured = self.surface_morph.card_height.clone();
        let card = v_flex()
            .id(overlay_id)
            .debug_selector(move || {
                if separate {
                    "plugin-system-popover"
                } else {
                    "plugin-popover"
                }
                .into()
            })
            .flex_shrink_0()
            .w(width)
            .max_w((viewport.width - px(24.)).max(px(0.)))
            .max_h(height)
            .overflow_hidden()
            .map(|el| crate::ui::raised(el, palette, 16., crate::ui::palette::Elevation::Raised))
            .bg(if show_header {
                palette.surface_bg
            } else {
                palette.tray_bg
            })
            .when(!docked, |card| {
                let viewport = Bounds::new(Point::default(), viewport);
                super::motion::moving_surface(
                    card.absolute()
                        .map(|card| {
                            if system {
                                card.left(px(RAIL_WIDTH))
                                    .bottom(px(52. - 8. * (1. - progress)))
                            } else {
                                card.top(top - px(8. * (1. - progress))).right(inset)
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
                                    && !other_triggers
                                        .borrow()
                                        .iter()
                                        .any(|b| b.contains(&event.position))
                                    && (system || view.plugins.right.system_popover.is_none())
                                    && !view.plugin_slot_menu_open(PluginSlot::Popover, &plugin)
                                {
                                    if system {
                                        view.close_system_popover(cx);
                                    } else {
                                        view.dismiss_plugin_popover(cx);
                                    }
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
                                .debug_selector(move || {
                                    if separate {
                                        "close-plugin-system-popover"
                                    } else {
                                        "close-plugin-popover"
                                    }
                                    .into()
                                })
                                .size(px(22.))
                                .text_color(palette.text_secondary)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    if system {
                                        view.close_system_popover(cx);
                                    } else {
                                        view.dismiss_plugin_popover(cx);
                                    }
                                })),
                        ),
                )
            })
            .child({
                let body = v_flex()
                    .id(scroll_id.clone())
                    .when(morphing, |body| {
                        body.opacity(self.surface_morph.content_opacity())
                    })
                    .min_h_0()
                    .p_2p5()
                    .when_else(
                        progressive,
                        |el| el.overflow_hidden(),
                        |el| {
                            el.overflow_y_scroll()
                                .when_some(scroll, |el, scroll| el.track_scroll(&scroll))
                        },
                    )
                    .when(morphing, |el| {
                        el.flex_shrink_0()
                            .max_h((height - fixed_height).max(px(0.)))
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        measured.set(bounds.size.height + fixed_height)
                                    },
                                    |_, _, _, _| (),
                                )
                                .absolute()
                                .inset_0(),
                            )
                    })
                    .child(content.unwrap_or_else(|| {
                        Label::new("正在加载…")
                            .text_sm()
                            .text_color(palette.text_secondary)
                            .into_any_element()
                    }));
                if progressive || morphing {
                    body.into_any_element()
                } else {
                    super::motion::enter(
                        body,
                        (ElementId::from("popover-content"), scroll_id),
                        super::motion::HOVER,
                        point(px(0.), px(0.)),
                        false,
                        cx,
                    )
                }
            })
            .when(!system, |el| {
                el.child(self.surface_morph.record(1.)).child(
                    div()
                        .flex_shrink_0()
                        .h(px(self.morph_offset(SurfaceMode::Card, window, cx))),
                )
            })
            .children(handle.map(|grip| grip.when(morphing, |el| el.mt_auto())))
            .children(resize);
        Some((docked, card))
    }
}

use gpui_kit::prelude::FluentBuilder as _;
use tether_plugins::{BadgeState, RailEntrySpec, SidebarMode};

fn badge(state: Option<&BadgeState>, cx: &App) -> Option<Div> {
    let state = state.filter(|state| state.dot || state.count > 0)?;
    let palette = Palette::current(cx);
    Some(
        div()
            .absolute()
            .top_0()
            .right_0()
            .bg(tone_color(state.tone.as_deref(), cx).unwrap_or(palette.unread_dot))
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
        chrome: &mut Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let workspace = self.plugin_markdown_workspace();
        let mut tools = self.plugin_header_actions(HeaderActionPlacement::Context, cx);
        let webview = self.plugin_webview_target() == Some((id, PluginSlot::MainView));
        let card = self.plugins.cards.get_mut(id)?;
        let manifest = &card.snapshot.manifest;
        let has_main_header = manifest.slots.contains(&PluginSlot::MainHeader);
        let header_tabs = self
            .plugins
            .tabs_by_view
            .get(&self.view)
            .filter(|tabs| !tabs.items.is_empty());
        let mut has_strip = false;
        if header_tabs.is_some() {
            if let Some(root) = card.snapshot.views.get(&PluginSlot::MainHeader) {
                root.visit(&mut |node| {
                    has_strip |= matches!(node, tether_plugins::UiNode::TabStrip(_))
                });
            }
        }
        let compact = header_tabs.filter(|_| !has_strip).map(|tabs| {
            super::tab_strip::render_with_aux(
                crate::ui::tab_strip::TabStrip {
                    items: vec![],
                    active_id: None,
                    add_tooltip: None,
                    grow: false,
                    max_width: 150.,
                    reorder_from: None,
                },
                Some(tabs),
                format!("aux-tabs:{id}").into(),
                window,
                cx,
                |_, _, _, _| {},
            )
        });
        let hide_header = manifest
            .entries
            .rail
            .as_ref()
            .is_some_and(|entry| entry.hides_host_header());
        let title = manifest.name.clone();
        // 两个槽位共享同一个可消费的占位内容，先渲染工具区。
        let header_tools = manifest
            .slots
            .contains(&PluginSlot::HeaderTools)
            .then(|| {
                card.render_slot(
                    PluginSlot::HeaderTools,
                    false,
                    workspace.as_deref(),
                    &self.state,
                    &self.thumbnails,
                    &self.plugins.right_panel_triggers,
                    &self.plugins.popover_triggers,
                    None,
                    &mut tools,
                    window,
                    cx,
                )
            })
            .flatten();
        *chrome = Some(
            h_flex()
                .debug_selector(|| "plugin-header-tools".into())
                .min_w_0()
                .h(px(CHROME_TOP))
                .gap_2()
                .justify_end()
                .children(compact)
                .children(header_tools)
                .children(tools.take()),
        );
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
                    header_tabs,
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
        let header = crate::ui::browser_header(palette);
        if has_main_header || !hide_header {
            Some(
                header
                    .debug_selector(|| "plugin-main-header".into())
                    .when(toast.is_some(), |el| el.gap_3())
                    .when(content.is_none() || toast.is_some(), |el| el.pr_4())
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
                    ),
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
        #[cfg(target_os = "macos")]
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
                    // 左下角系统浮卡只有实际覆盖右侧原生页面时才隐藏它。
                    let system_edge = self
                        .plugins
                        .right
                        .system_popover
                        .as_ref()
                        .and_then(|p| self.plugins.cards.get(&p.plugin_id))
                        .map(|card| px(RAIL_WIDTH) + card.system_popover_width());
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
                            let occluded =
                                occluded || system_edge.is_some_and(|x| x > bounds.left());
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
                    None,
                    &mut None,
                    window,
                    cx,
                )
            })
        };
        let content = content.or_else(|| {
            self.surface_morph
                .preview(id, slot)
                .map(|root| super::surface_preview(root, cx))
        });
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
        let scroll = (slot == PluginSlot::CommandTab && !fixed)
            .then(|| {
                self.plugins
                    .widgets_mut(id, Surface::Slot(slot))
                    .map(|w| w.outer_scroll.clone())
            })
            .flatten();
        let content = v_flex()
            .id(content_id)
            .when_some(scroll, |el, scroll| el.track_scroll(&scroll))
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
            .when(sidebar, |el| el.w_full().h_full().flex_shrink_0())
            .when(!sidebar, |el| el.flex_1().min_w_0())
            .children(tab_toast)
            .child(content)
            .when(slot == PluginSlot::CommandTab, |el| {
                el.children(
                    self.composer_footer(window, cx)
                        .map(|footer| footer.px_3().mb_2()),
                )
            })
    }

    pub(in crate::ui) fn sync_plugin_visibility(&mut self, panel: bool) {
        let worker = self.plugins.worker.as_ref();
        let mut visible = std::collections::BTreeSet::new();
        for (id, card) in self.plugins.cards.iter().filter(|(_, c)| c.rail_enabled()) {
            for &slot in &card.snapshot.manifest.slots {
                let show = match slot {
                    PluginSlot::CommandTab => {
                        self.plugins.tabs(&self.view).active.as_ref() == Some(id)
                    }
                    PluginSlot::RightPanel => {
                        panel
                            && (self.plugins.visible_panel_id() == Some(id.as_str())
                                || self.plugin_webview_target() == Some((id.as_str(), slot)))
                    }
                    PluginSlot::Popover => {
                        self.plugins
                            .right
                            .popover
                            .as_ref()
                            .is_some_and(|popover| &popover.plugin_id == id)
                            || self
                                .plugins
                                .right
                                .system_popover
                                .as_ref()
                                .is_some_and(|p| &p.plugin_id == id)
                    }
                    PluginSlot::SettingsSection => self.view == View::Settings,
                    PluginSlot::Modal => self
                        .plugins
                        .modal
                        .as_ref()
                        .is_some_and(|modal| &modal.plugin_id == id),
                    PluginSlot::MainView if self.plugins.tabs(&self.view).active.is_some() => false,
                    PluginSlot::MainView | PluginSlot::MainHeader | PluginSlot::HeaderTools => {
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
                && self.plugins.right.inspector.is_some()
                && self.plugins.right.panel_plugin.as_ref() == Some(id)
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
                // 同一插件跨形态换槽时保留各槽的阅读位置。真正离开插件才回收。
                if !visible.iter().any(|(owner, dest)| {
                    owner == id
                        && matches!(
                            dest,
                            PluginSlot::Popover
                                | PluginSlot::RightPanel
                                | PluginSlot::CommandTab
                                | PluginSlot::Modal
                        )
                }) {
                    widgets.message_disclosures.clear();
                    widgets.timeline_views.clear();
                }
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
                            if message.collapsed.unwrap_or(false) {
                                return;
                            }
                            if let Some(blocks) = &message.blocks {
                                for block in blocks {
                                    if let tether_plugins::ui::ChatMessageBlock::TurnStream {
                                        session_id,
                                        include,
                                        ..
                                    } = block
                                    {
                                        if include.as_ref().is_none_or(|parts| !parts.is_empty()) {
                                            sessions.insert(session_id.clone());
                                        }
                                    }
                                }
                            } else if let Some(source) = &message.source_turn {
                                if message.process_groups.is_none()
                                    || message.changed_files.is_none()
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
        let mut entries: Vec<_> = self.right_surface().into_iter().collect();
        if let Some(id) = &self.plugins.tabs(&self.view).active {
            if visible.contains(&(id.clone(), PluginSlot::CommandTab))
                && !entries.iter().any(|s| s.mode == SurfaceMode::Tab)
            {
                entries.push(SurfaceSelection {
                    plugin_id: id.clone(),
                    entry_id: self.plugins.tabs(&self.view).entries.get(id).cloned(),
                    mode: SurfaceMode::Tab,
                });
            }
        }
        if let Some(p) = &self.plugins.right.system_popover {
            entries.push(SurfaceSelection {
                plugin_id: p.plugin_id.clone(),
                entry_id: Some(p.action_id.clone()),
                mode: SurfaceMode::Card,
            });
        }
        if let Some(worker) = worker {
            for (from, to, show) in [
                (&self.plugins.visible_entries, &entries, false),
                (&entries, &self.plugins.visible_entries, true),
            ] {
                for selection in from.iter().filter(|s| !to.contains(s)) {
                    if let Some(entry) = &selection.entry_id {
                        worker.surface_changed(&selection.plugin_id, entry, selection.mode, show);
                    }
                }
            }
        }
        self.plugins.visible_entries = entries;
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
            .filter(|(_, card)| card.snapshot.enabled)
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
