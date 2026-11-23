mod management;

#[cfg(test)]
mod tests;

use std::{
    collections::{btree_map::Entry, BTreeMap, HashMap},
    io,
    sync::Arc,
};

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::Button,
        input::{Input, InputEvent, InputState},
        label::Label,
        menu::{DropdownMenu, PopupMenuItem},
        tab::{Tab, TabBar},
        text::TextView,
        tooltip::Tooltip,
        ActiveTheme, Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use serde_json::{json, Value};
use tether_plugins::{
    PluginDiscoveryIssue, PluginSlot, PluginSnapshot, PluginState, SelectOption, TabItem, UiNode,
};

use crate::{
    icons::AppIcon,
    plugin_worker::{PluginCatalog, PluginOperation, PluginStartup, PluginWorker},
};

use super::{
    icon_button, palette::Palette, pill, settings_card, toast::ToastKind, TetherWindow, CHROME_TOP,
    PLUGIN_PANEL_WIDTH,
};

#[derive(Default)]
pub(super) struct PluginsState {
    pub(super) worker: Option<PluginWorker>,
    cards: BTreeMap<String, PluginCard>,
    issues: Arc<[PluginDiscoveryIssue]>,
    scan: u64,
    error: Option<SharedString>,
    pending: Option<PluginOperation>,
}

struct PluginCard {
    snapshot: Arc<PluginSnapshot>,
    widgets: BTreeMap<PluginSlot, PluginWidgets>,
    logs_open: bool,
}

#[derive(Default)]
struct PluginWidgets {
    inputs: HashMap<SharedString, PluginInput>,
    tabs: HashMap<SharedString, String>,
    selects: HashMap<SharedString, SelectChoice>,
}

struct PluginInput {
    action_id: String,
    declared: String,
    placeholder: String,
    state: Entity<InputState>,
    _subscription: Subscription,
}

#[derive(Clone)]
struct SelectChoice {
    action_id: String,
    declared: Option<String>,
    value: String,
}

pub(super) fn initial_panel_open(value: Option<&str>) -> bool {
    value == Some("1")
}

impl TetherWindow {
    pub(super) fn attach_plugins(
        &mut self,
        startup: io::Result<PluginStartup>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let PluginStartup {
            worker,
            mut updates,
            stopped,
        } = match startup {
            Ok(startup) => startup,
            Err(error) => {
                self.plugins.error = Some(format!("启动插件后台失败：{error}").into());
                return;
            }
        };
        worker.observe_app_quit(stopped, cx);
        self.plugins.worker = Some(worker);
        cx.spawn_in(window, async move |view, cx| {
            while updates.changed().await.is_ok() {
                let catalog = updates.borrow_and_update().clone();
                if view
                    .update_in(cx, |view, _, cx| {
                        view.plugins.sync(catalog);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = view.update_in(cx, |view, _, cx| {
                view.plugins = PluginsState {
                    error: Some("插件后台已停止".into()),
                    ..Default::default()
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn plugin_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let content = self.plugin_contents(PluginSlot::RightPanel, window, cx);
        let empty = content.is_empty();
        let theme = cx.theme();
        let palette = Palette::current(cx);
        v_flex()
            .w(px(PLUGIN_PANEL_WIDTH))
            .flex_shrink_0()
            .bg(palette.sidebar_bg)
            .border_l_1()
            .border_color(palette.hairline)
            .child(
                h_flex()
                    .debug_selector(|| "plugin-panel-header".into())
                    .h(px(CHROME_TOP))
                    .flex_shrink_0()
                    .px_4()
                    .justify_between()
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(Label::new("插件面板").text_sm().font_semibold())
                    .child(
                        icon_button("close-plugin-panel", AppIcon::Close, "关闭插件面板")
                            .text_color(palette.text_secondary)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.plugin_panel_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("plugin-content")
                    .flex_1()
                    .min_h_0()
                    .px_4()
                    .pb_4()
                    .gap_3()
                    .overflow_y_scroll()
                    .children(content)
                    .when(empty, |this| {
                        this.child(
                            Label::new(
                                if self.startup_error.is_some() || self.plugins.error.is_some() {
                                    "插件宿主不可用"
                                } else if self.plugins.scan != 0 {
                                    "暂无运行中的插件面板"
                                } else {
                                    "正在发现插件…"
                                },
                            )
                            .text_sm()
                            .text_color(theme.muted_foreground),
                        )
                    }),
            )
    }

    pub(super) fn plugin_rail(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let content = self.plugin_contents(PluginSlot::LeftRail, window, cx);
        (!content.is_empty()).then(|| {
            v_flex()
                .id("plugin-rail")
                .w_full()
                .min_h_0()
                .gap_2()
                .px_1()
                .pt_2()
                .border_t_1()
                .border_color(cx.theme().sidebar_border)
                .overflow_y_scroll()
                .children(content)
        })
    }

    pub(super) fn plugin_status(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let content = self.plugin_contents(PluginSlot::StatusBar, window, cx);
        (!content.is_empty()).then(|| {
            h_flex()
                .id("plugin-status")
                .w_full()
                .gap_2()
                .flex_wrap()
                .children(content)
        })
    }

    pub(super) fn plugin_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let content = self.plugin_contents(PluginSlot::SettingsSection, window, cx);
        (!content.is_empty()).then(|| {
            settings_card(Palette::current(cx))
                .child(Label::new("插件设置").text_size(px(18.)).font_semibold())
                .children(content)
        })
    }

    fn plugin_contents(
        &mut self,
        slot: PluginSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let pending = self.plugins.pending.as_ref();
        self.plugins
            .cards
            .values_mut()
            .filter_map(|card| {
                let snapshot = &card.snapshot;
                let root = snapshot.views.get(&slot)?;
                let id = &snapshot.manifest.id;
                let path: SharedString = format!("plugin/{slot:?}/{id}").into();
                let tree = PluginRenderer {
                    plugin: id,
                    slot,
                    widgets: card.widgets.entry(slot).or_default(),
                    window,
                    cx,
                }
                .node(root, "root".into());
                let theme = cx.theme();
                let content = v_flex().id(path).min_w_0();
                let content = match slot {
                    PluginSlot::RightPanel => content
                        .gap_3()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme.sidebar_border)
                        .bg(theme.background)
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Label::new(snapshot.manifest.name.clone())
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .font_medium(),
                                )
                                .child(management::reload_button(id, true, pending, cx)),
                        ),
                    PluginSlot::SettingsSection => content
                        .gap_2()
                        .pt_3()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(
                            Label::new(snapshot.manifest.name.clone())
                                .text_sm()
                                .font_medium(),
                        ),
                    PluginSlot::LeftRail => content.w_full().overflow_hidden(),
                    PluginSlot::StatusBar => content
                        .max_w(px(176.))
                        .h_full()
                        .flex_shrink_0()
                        .justify_center()
                        .overflow_hidden(),
                };
                Some(content.child(tree))
            })
            .collect()
    }

    fn plugin_action(
        &mut self,
        plugin: &str,
        action: &str,
        payload: Value,
        on_sent: impl FnOnce(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.plugins.worker.as_ref().and_then(|worker| {
            worker.dispatch_action(plugin.to_owned(), action.to_owned(), payload)
        }) else {
            self.toast(ToastKind::Warning, "插件后台不可用", cx);
            return;
        };
        cx.spawn(async move |view, cx| {
            let result = result.await;
            let _ = view.update(cx, |view, cx| match result {
                Ok(Ok(())) => {
                    on_sent(view);
                    view.toast(ToastKind::Success, "已发送插件操作", cx);
                }
                Ok(Err(error)) => {
                    view.toast(ToastKind::Warning, format!("发送插件操作失败：{error}"), cx)
                }
                Err(_) => view.toast(ToastKind::Warning, "插件后台已停止", cx),
            });
        })
        .detach();
    }
}

impl PluginsState {
    fn sync(&mut self, catalog: PluginCatalog) {
        if self.scan != catalog.scan {
            self.cards.clear();
            self.scan = catalog.scan;
        }
        self.issues = catalog.issues;
        self.error = catalog.error.map(Into::into);
        for (id, snapshot) in catalog.plugins {
            match self.cards.entry(id) {
                Entry::Occupied(mut entry) => {
                    let card = entry.get_mut();
                    if snapshot.state != PluginState::Running
                        || card.snapshot.restart_count != snapshot.restart_count
                    {
                        card.widgets.clear();
                    }
                    card.snapshot = snapshot;
                }
                Entry::Vacant(entry) => {
                    entry.insert(PluginCard {
                        snapshot,
                        widgets: BTreeMap::new(),
                        logs_open: false,
                    });
                }
            }
        }
    }

    fn widgets_mut(&mut self, plugin: &str, slot: PluginSlot) -> Option<&mut PluginWidgets> {
        self.cards.get_mut(plugin)?.widgets.get_mut(&slot)
    }
}

struct PluginRenderer<'a, 'cx> {
    plugin: &'a str,
    slot: PluginSlot,
    widgets: &'a mut PluginWidgets,
    window: &'a mut Window,
    cx: &'a mut Context<'cx, TetherWindow>,
}

impl PluginRenderer<'_, '_> {
    fn node(&mut self, node: &UiNode, path: SharedString) -> AnyElement {
        let compact = matches!(self.slot, PluginSlot::StatusBar | PluginSlot::LeftRail);
        let theme = self.cx.theme();
        match node {
            UiNode::Row { children }
            | UiNode::Column { children }
            | UiNode::Card { children, .. } => {
                let container = match node {
                    UiNode::Row { .. } => {
                        h_flex().when(self.slot != PluginSlot::StatusBar, |row| row.flex_wrap())
                    }
                    UiNode::Card { title, .. } => v_flex()
                        .when(
                            self.slot != PluginSlot::RightPanel || path.as_str() != "root",
                            |card| {
                                card.p(if compact { px(3.) } else { px(12.) })
                                    .rounded_md()
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.background)
                            },
                        )
                        .children(
                            title
                                .as_ref()
                                .map(|title| Label::new(title.clone()).text_sm().font_semibold()),
                        ),
                    _ => v_flex(),
                };
                container
                    .id(path.clone())
                    .min_w_0()
                    .max_w_full()
                    .gap(if compact { px(4.) } else { px(8.) })
                    .children(
                        children.iter().enumerate().map(|(index, child)| {
                            self.node(child, format!("{path}/{index}").into())
                        }),
                    )
                    .into_any_element()
            }
            UiNode::Text { value, muted } => Label::new(value.clone())
                .id(path)
                .min_w_0()
                .max_w_full()
                .when(compact, |text| text.text_xs().truncate())
                .when(!compact, |text| text.text_sm())
                .when(*muted, |text| text.text_color(theme.muted_foreground))
                .into_any_element(),
            UiNode::Badge { label, tone } => {
                let tint = match tone.as_deref() {
                    Some("info") => Some(theme.info),
                    Some("success") => Some(theme.success),
                    Some("warning") => Some(theme.warning),
                    Some("danger") => Some(theme.danger),
                    _ => None,
                };
                pill(label.clone(), self.cx)
                    .id(path)
                    .max_w_full()
                    .self_start()
                    .when_some(tint, |badge, tint| badge.bg(tint.opacity(0.15)))
                    .into_any_element()
            }
            UiNode::Markdown { content } => div()
                .min_w_0()
                .max_w_full()
                .text_sm()
                .child(TextView::markdown(path, content.clone()))
                .into_any_element(),
            UiNode::Button { label, action_id } => {
                let plugin = self.plugin.to_owned();
                let action_id = action_id.clone();
                Button::new(path)
                    .outline()
                    .small()
                    .min_w_0()
                    .max_w_full()
                    .self_start()
                    .when(compact, |button| button.xsmall())
                    .tooltip(label.clone())
                    .accessibility_label(label.clone())
                    .child(Label::new(label.clone()).min_w_0().truncate())
                    .on_click(self.cx.listener(move |view, _, _, cx| {
                        view.plugin_action(&plugin, &action_id, Value::Null, |_| {}, cx);
                    }))
                    .into_any_element()
            }
            UiNode::Input {
                placeholder,
                action_id,
                value,
            } => {
                if self
                    .widgets
                    .inputs
                    .get(&path)
                    .is_some_and(|input| input.action_id != *action_id)
                {
                    self.widgets.inputs.remove(&path);
                }
                let input = self.widgets.inputs.entry(path).or_insert_with(|| {
                    let state = self.cx.new(|cx| {
                        InputState::new(self.window, cx)
                            .placeholder(placeholder.clone())
                            .default_value(value.clone())
                    });
                    let plugin = self.plugin.to_owned();
                    let action = action_id.clone();
                    let subscription = self.cx.subscribe_in(
                        &state,
                        self.window,
                        move |view, input, event, _, cx| {
                            if matches!(
                                event,
                                InputEvent::PressEnter {
                                    secondary: false,
                                    shift: false
                                }
                            ) {
                                let value = input.read(cx).value();
                                view.plugin_action(
                                    &plugin,
                                    &action,
                                    json!({ "value": value.as_str() }),
                                    |_| {},
                                    cx,
                                );
                            }
                        },
                    );
                    PluginInput {
                        action_id: action_id.clone(),
                        declared: value.clone(),
                        placeholder: placeholder.clone(),
                        state,
                        _subscription: subscription,
                    }
                });
                if input.declared != *value {
                    if input.state.read(self.cx).value().as_str() != value {
                        input.state.update(self.cx, |input, cx| {
                            input.set_value(value.clone(), self.window, cx)
                        });
                    }
                    input.declared.clone_from(value);
                }
                if input.placeholder != *placeholder {
                    input.state.update(self.cx, |input, cx| {
                        input.set_placeholder(placeholder.clone(), self.window, cx)
                    });
                    input.placeholder.clone_from(placeholder);
                }
                Input::new(&input.state)
                    .small()
                    .min_w_0()
                    .w_full()
                    .aria_label(if placeholder.is_empty() {
                        "插件输入".into()
                    } else {
                        SharedString::from(placeholder.clone())
                    })
                    .into_any_element()
            }
            UiNode::Tabs { tabs, active_tab } => self.tabs(path, tabs, active_tab.as_deref()),
            UiNode::Table { columns, rows } => {
                render_table(path, columns, rows, self.cx).into_any_element()
            }
            UiNode::LogList { entries } => {
                render_logs(path, entries.iter().cloned().map(Into::into), self.cx)
                    .into_any_element()
            }
            UiNode::Select {
                action_id,
                options,
                selected,
                placeholder,
            } => self.select(
                path,
                action_id,
                options,
                selected.as_deref(),
                placeholder.as_deref(),
            ),
        }
    }

    fn tabs(&mut self, path: SharedString, tabs: &[TabItem], declared: Option<&str>) -> AnyElement {
        let chosen = self.widgets.tabs.get(&path).map(String::as_str);
        let Some(active) = active_tab_index(tabs, declared, chosen) else {
            return div().into_any_element();
        };
        let plugin = self.plugin.to_owned();
        let slot = self.slot;
        let ids: Vec<_> = tabs.iter().map(|tab| tab.id.clone()).collect();
        let control = path.clone();
        let bar = TabBar::new("tab-bar")
            .underline()
            .small()
            .w_full()
            .min_w_0()
            .max_width(px(if slot == PluginSlot::LeftRail {
                38.
            } else {
                132.
            }))
            .children(tabs.iter().map(|tab| Tab::from(tab.label.clone())))
            .selected_index(active)
            .on_click(self.cx.listener(move |view, index: &usize, _, cx| {
                if let Some(widgets) = view.plugins.widgets_mut(&plugin, slot) {
                    widgets.tabs.insert(control.clone(), ids[*index].clone());
                    cx.notify();
                }
            }));
        let tab = &tabs[active];
        let tab_path = format!("{path}/tab:{}:{}", tab.id.len(), tab.id);
        v_flex()
            .id(path)
            .min_w_0()
            .w_full()
            .gap_2()
            .child(bar)
            .children(
                tab.children
                    .iter()
                    .enumerate()
                    .map(|(index, child)| self.node(child, format!("{tab_path}/{index}").into())),
            )
            .into_any_element()
    }

    fn select(
        &mut self,
        path: SharedString,
        action_id: &str,
        options: &[SelectOption],
        declared: Option<&str>,
        placeholder: Option<&str>,
    ) -> AnyElement {
        let (selected, keep_choice) = selected_option(
            options,
            action_id,
            declared,
            self.widgets.selects.get(&path),
        );
        if !keep_choice {
            self.widgets.selects.remove(&path);
        }
        let title: SharedString = selected
            .map_or_else(
                || placeholder.unwrap_or("请选择").to_owned(),
                |option| option.label.clone(),
            )
            .into();
        let selected = selected.map(|option| option.value.clone());
        let plugin = self.plugin.to_owned();
        let action_id = action_id.to_owned();
        let slot = self.slot;
        let declared = declared.map(str::to_owned);
        let options = options.to_vec();
        let view = self.cx.weak_entity();
        let overlay_view = view.clone();
        let overlay_key = SharedString::from(format!("plugin/{slot:?}/{plugin}/{path}"));
        let menu_key = overlay_key.clone();
        let compact = matches!(slot, PluginSlot::LeftRail | PluginSlot::StatusBar);
        Button::new(path.clone())
            .outline()
            .small()
            .min_w_0()
            .max_w_full()
            .when(!compact, |button| button.w_full())
            .when(compact, |button| button.xsmall())
            .when(slot == PluginSlot::LeftRail, |button| button.px_1())
            .disabled(options.is_empty())
            .accessibility_label(title.clone())
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .justify_between()
                    .gap_1()
                    .child(Label::new(title).min_w_0().truncate())
                    .child(
                        Icon::new(AppIcon::ChevronDown)
                            .size(px(14.))
                            .flex_shrink_0(),
                    ),
            )
            .dropdown_menu(move |menu, _, cx| {
                TetherWindow::clear_overlay_on_menu_release(view.clone(), menu_key.clone(), cx);
                options.iter().fold(
                    menu.min_w(px(144.)).max_w(px(320.)).scrollable(true),
                    |menu, option| {
                        let change = selection_payload(selected.as_deref(), &option.value);
                        let choice = SelectChoice {
                            action_id: action_id.clone(),
                            declared: declared.clone(),
                            value: option.value.clone(),
                        };
                        let view = view.clone();
                        let plugin = plugin.clone();
                        let path = path.clone();
                        menu.item(
                            PopupMenuItem::new(option.label.clone())
                                .when(change.is_none(), |item| {
                                    item.icon(Icon::new(AppIcon::Check))
                                })
                                .on_click(move |_, _, cx| {
                                    if let Some(payload) = &change {
                                        let _ = view.update(cx, |view, cx| {
                                            let selected_plugin = plugin.clone();
                                            let path = path.clone();
                                            let selected = choice.clone();
                                            view.plugin_action(
                                                &plugin,
                                                &choice.action_id,
                                                payload.clone(),
                                                move |view| {
                                                    if let Some(widgets) = view
                                                        .plugins
                                                        .widgets_mut(&selected_plugin, slot)
                                                    {
                                                        widgets.selects.insert(path, selected);
                                                    }
                                                },
                                                cx,
                                            );
                                        });
                                    }
                                }),
                        )
                    },
                )
            })
            .on_open_change(move |open, _, cx| {
                let _ = overlay_view.update(cx, |view, cx| {
                    view.set_overlay_open(overlay_key.clone(), *open, cx);
                });
            })
            .into_any_element()
    }
}

fn active_tab_index(
    tabs: &[TabItem],
    declared: Option<&str>,
    chosen: Option<&str>,
) -> Option<usize> {
    let index = |id: &str| tabs.iter().position(|tab| tab.id == id);
    chosen
        .and_then(index)
        .or_else(|| declared.and_then(index))
        .or_else(|| (!tabs.is_empty()).then_some(0))
}

fn selected_option<'a>(
    options: &'a [SelectOption],
    action_id: &str,
    declared: Option<&str>,
    chosen: Option<&SelectChoice>,
) -> (Option<&'a SelectOption>, bool) {
    let option = |value: &str| options.iter().find(|option| option.value == value);
    let local = chosen
        .filter(|choice| choice.action_id == action_id && choice.declared.as_deref() == declared)
        .and_then(|choice| option(&choice.value));
    (local.or_else(|| declared.and_then(option)), local.is_some())
}

fn selection_payload(current: Option<&str>, value: &str) -> Option<Value> {
    (current != Some(value)).then(|| json!({ "value": value }))
}

fn render_table(
    path: SharedString,
    columns: &[String],
    rows: &[Vec<String>],
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let count = columns
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or_default());
    let line = |id: ElementId, values: &[String], header: bool| {
        h_flex()
            .id(id)
            .w_full()
            .border_color(theme.border)
            .when(header, |row| row.bg(theme.muted).font_semibold())
            .when(!header, |row| row.border_t_1())
            .children((0..count).map(|index| {
                let text = SharedString::from(values.get(index).cloned().unwrap_or_default());
                div()
                    .id(index)
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .py_1p5()
                    .when(index > 0, |cell| {
                        cell.border_l_1().border_color(theme.border)
                    })
                    .when(!text.is_empty(), |cell| {
                        cell.tooltip({
                            let text = text.clone();
                            move |window, cx| {
                                Tooltip::new(text.clone()).max_w(px(360.)).build(window, cx)
                            }
                        })
                    })
                    .child(Label::new(text).truncate())
            }))
    };
    v_flex()
        .id(path)
        .w_full()
        .min_w_0()
        .text_xs()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .overflow_x_scroll()
        .child(
            v_flex()
                .w_full()
                .min_w(px(count as f32 * 80.))
                .when(count > 0, |table| {
                    table.child(line("head".into(), columns, true))
                })
                .children(
                    rows.iter()
                        .enumerate()
                        .map(|(index, row)| line(index.into(), row, false)),
                )
                .when(rows.is_empty(), |table| {
                    table.child(
                        Label::new("暂无数据")
                            .px_2()
                            .py_1p5()
                            .text_color(theme.muted_foreground),
                    )
                }),
        )
}

fn render_logs(
    id: impl Into<ElementId>,
    entries: impl Iterator<Item = SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let mut entries = entries.peekable();
    let empty = entries.peek().is_none();
    v_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .max_h(px(156.))
        .gap_1()
        .p_2()
        .rounded_md()
        .bg(theme.muted)
        .overflow_y_scroll()
        .text_xs()
        .when(empty, |logs| {
            logs.child(Label::new("暂无日志").text_color(theme.muted_foreground))
        })
        .children(entries.enumerate().map(|(index, line)| {
            Label::new(line)
                .id(index)
                .min_w_0()
                .font_family(theme.mono_font_family.clone())
        }))
}
