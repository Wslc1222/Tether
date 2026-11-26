mod management;
mod settings;
mod surfaces;

#[cfg(test)]
mod tests;

use std::{
    cell::RefCell,
    collections::{btree_map::Entry, BTreeMap, HashMap},
    io,
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        label::Label,
        menu::{DropdownMenu, PopupMenuItem},
        progress::Progress,
        switch::Switch,
        tab::{Tab, TabBar},
        text::{MarkdownExtensions, TextView},
        tooltip::Tooltip,
        ActiveTheme, Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use serde_json::{json, Value};
use tether_plugins::{
    PluginDiscoveryIssue, PluginSlot, PluginSnapshot, PluginState, PluginUiEffect, SelectOption,
    TabItem, UiNode,
};

use crate::{
    icons::AppIcon,
    plugin_worker::{PluginCatalog, PluginOperation, PluginStartup, PluginWorker},
};

use super::{
    icon_button, palette::Palette, pill, toast::ToastKind, TetherWindow, CHROME_TOP,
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
    popover: Option<(String, String)>,
    pub(super) popover_triggers: Rc<RefCell<Vec<Bounds<Pixels>>>>,
}

struct PluginCard {
    snapshot: Arc<PluginSnapshot>,
    widgets: BTreeMap<PluginSlot, PluginWidgets>,
    logs_open: bool,
    settings: settings::PluginSettingsForm,
}

#[derive(Default)]
struct PluginWidgets {
    inputs: HashMap<SharedString, PluginInput>,
    tabs: HashMap<SharedString, String>,
    selects: HashMap<SharedString, SelectChoice>,
    switches: HashMap<SharedString, (String, bool, bool)>,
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
            effects,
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
        cx.spawn(async move |view, cx| {
            while let Ok((plugin, effect)) = effects.recv().await {
                if view
                    .update(cx, |view, cx| match effect {
                        PluginUiEffect::Toast { message, tone } => {
                            let kind = match tone.as_deref() {
                                Some("success") => ToastKind::Success,
                                Some("warning" | "danger" | "error") => ToastKind::Warning,
                                _ => ToastKind::Info,
                            };
                            view.toast(kind, message, cx);
                        }
                        PluginUiEffect::DismissPopover => {
                            if view
                                .plugins
                                .popover
                                .as_ref()
                                .is_some_and(|(id, _)| id == &plugin)
                            {
                                view.close_plugin_popover(cx);
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |view, cx| {
            while updates.changed().await.is_ok() {
                let catalog = updates.borrow_and_update().clone();
                if view
                    .update_in(cx, |view, _, cx| {
                        view.sync_plugin_catalog(catalog, cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = view.update_in(cx, |view, _, cx| {
                view.close_plugin_popover(cx);
                view.plugins = PluginsState {
                    error: Some("插件后台已停止".into()),
                    ..Default::default()
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn sync_plugin_catalog(&mut self, catalog: PluginCatalog, cx: &mut Context<Self>) {
        self.plugins.sync(catalog);
        if self
            .plugins
            .popover
            .as_ref()
            .is_some_and(|(id, _)| !self.plugins.cards.get(id).is_some_and(PluginCard::running))
        {
            self.close_plugin_popover(cx);
        }
        cx.notify();
    }

    pub(super) fn plugin_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let pending = self.plugins.pending.as_ref();
        let content: Vec<_> = self
            .plugins
            .cards
            .values_mut()
            .filter_map(|card| {
                let tree = card.render_slot(PluginSlot::RightPanel, window, cx)?;
                let manifest = &card.snapshot.manifest;
                let theme = cx.theme();
                Some(
                    v_flex()
                        .id(SharedString::from(manifest.id.clone()))
                        .min_w_0()
                        .flex_shrink_0()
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
                                    Label::new(manifest.name.clone())
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_sm()
                                        .font_medium(),
                                )
                                .child(management::reload_button(&manifest.id, true, pending, cx)),
                        )
                        .child(tree),
                )
            })
            .collect();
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
                                view.set_plugin_panel_open(false, cx);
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

    pub(super) fn plugin_status(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let items = self
            .plugins
            .cards
            .values()
            .flat_map(|card| &card.snapshot.status_items);
        let content: Vec<_> = items.map(|item| pill(item.label.clone(), cx)).collect();
        (!content.is_empty()).then(|| {
            h_flex()
                .id("plugin-status")
                .w_full()
                .gap_2()
                .flex_wrap()
                .children(content)
        })
    }

    fn plugin_action(
        &mut self,
        plugin: &str,
        action: &str,
        payload: Value,
        origin: (&'static str, Option<PluginSlot>),
        on_sent: impl FnOnce(&mut Self) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.plugins.worker.as_ref().and_then(|worker| {
            worker.dispatch_action(
                plugin.to_owned(),
                action.to_owned(),
                payload,
                origin.0,
                origin.1,
            )
        }) else {
            self.toast(ToastKind::Warning, "插件后台不可用", cx);
            return;
        };
        cx.spawn(async move |view, cx| {
            let result = result.await;
            let _ = view.update(cx, |view, cx| match result {
                Ok(Ok(())) => {
                    on_sent(view);
                    cx.notify();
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

impl PluginCard {
    fn running(&self) -> bool {
        self.snapshot.state == PluginState::Running
    }

    fn render_slot(
        &mut self,
        slot: PluginSlot,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
    ) -> Option<AnyElement> {
        if !self.running() {
            return None;
        }
        let root = self.snapshot.views.get(&slot)?;
        Some(
            PluginRenderer {
                plugin: &self.snapshot.manifest.id,
                slot,
                widgets: self.widgets.entry(slot).or_default(),
                window,
                cx,
            }
            .node(root, "root".into()),
        )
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
                        settings: settings::PluginSettingsForm::default(),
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
        let compact = self.slot == PluginSlot::Popover;
        let theme = self.cx.theme();
        match node {
            UiNode::Row { children }
            | UiNode::Column { children }
            | UiNode::Card { children, .. }
            | UiNode::Section { children, .. } => {
                let container = match node {
                    UiNode::Row { .. } => h_flex().flex_wrap(),
                    UiNode::Card {
                        title,
                        subtitle,
                        tone,
                        ..
                    } => v_flex()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(
                            tone_color(tone.as_deref(), self.cx)
                                .map_or(theme.border, |color| color.opacity(0.38)),
                        )
                        .children(
                            title
                                .as_ref()
                                .map(|title| Label::new(title.clone()).text_sm().font_semibold()),
                        )
                        .children(subtitle.as_ref().map(|subtitle| {
                            Label::new(subtitle.clone())
                                .text_xs()
                                .text_color(theme.muted_foreground)
                        })),
                    UiNode::Section { title, .. } => v_flex()
                        .pt_1()
                        .child(Label::new(title.clone()).text_sm().font_semibold()),
                    _ => v_flex(),
                };
                container
                    .id(path.clone())
                    .min_w_0()
                    .max_w_full()
                    .gap(if compact { px(6.) } else { px(8.) })
                    .children(
                        children.iter().enumerate().map(|(index, child)| {
                            self.node(child, format!("{path}/{index}").into())
                        }),
                    )
                    .into_any_element()
            }
            UiNode::Grid { columns, children } => {
                let columns = usize::from(*columns);
                v_flex()
                    .id(path.clone())
                    .debug_selector(|| "plugin-node:grid".into())
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .children(children.chunks(columns).enumerate().map(|(row, children)| {
                        h_flex()
                            .id(row)
                            .items_stretch()
                            .flex_wrap()
                            .w_full()
                            .gap_2()
                            .children(children.iter().enumerate().map(|(index, child)| {
                                div().flex_1().min_w(px(84.)).max_w_full().child(self.node(
                                    child,
                                    format!("{path}/{}", row * columns + index).into(),
                                ))
                            }))
                    }))
                    .into_any_element()
            }
            UiNode::Divider => div()
                .id(path)
                .w_full()
                .h(px(1.))
                .bg(theme.border)
                .into_any_element(),
            UiNode::Spacer { size } => div()
                .id(path)
                .flex_shrink_0()
                .size(px(match size.as_deref() {
                    Some("xs") => 4.,
                    Some("md") => 12.,
                    Some("lg") => 20.,
                    _ => 8.,
                }))
                .into_any_element(),
            UiNode::Text { value, tone, style } => {
                let text = Label::new(value.clone())
                    .id(path)
                    .min_w_0()
                    .max_w_full()
                    .when_some(tone_color(tone.as_deref(), self.cx), |text, color| {
                        text.text_color(color)
                    });
                match style.as_deref() {
                    Some("heading") => text.text_size(px(18.)).font_semibold(),
                    Some("title") => text.text_base().font_semibold(),
                    Some("label") => text.text_sm().font_medium(),
                    Some("caption") => text.text_xs(),
                    Some("mono") => text.text_xs().font_family(theme.mono_font_family.clone()),
                    _ => text.text_sm(),
                }
                .into_any_element()
            }
            UiNode::Badge { label, tone, icon } => h_flex()
                .id(path)
                .max_w_full()
                .min_w_0()
                .self_start()
                .gap_1()
                .px_2()
                .h(px(22.))
                .rounded(px(6.))
                .bg(tone_color(tone.as_deref(), self.cx)
                    .unwrap_or(theme.muted_foreground)
                    .opacity(0.12))
                .children(
                    icon.as_deref()
                        .and_then(surfaces::plugin_icon)
                        .map(|icon| Icon::new(icon).size(px(12.)).flex_shrink_0()),
                )
                .child(Label::new(label.clone()).text_xs().min_w_0().truncate())
                .into_any_element(),
            UiNode::Stat {
                label,
                value,
                unit,
                hint,
                tone,
            } => {
                let color = tone_color(tone.as_deref(), self.cx).unwrap_or(theme.foreground);
                v_flex()
                    .id(path)
                    .debug_selector(|| "plugin-node:stat".into())
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(theme.muted.opacity(0.5))
                    .child(
                        Label::new(label.clone())
                            .text_xs()
                            .text_color(theme.muted_foreground),
                    )
                    .child(
                        h_flex()
                            .items_end()
                            .flex_wrap()
                            .gap_1()
                            .child(
                                Label::new(value.clone())
                                    .text_size(px(18.))
                                    .font_semibold()
                                    .text_color(color),
                            )
                            .children(unit.as_ref().map(|unit| {
                                Label::new(unit.clone())
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                            })),
                    )
                    .children(hint.as_ref().map(|hint| {
                        Label::new(hint.clone())
                            .text_xs()
                            .text_color(theme.muted_foreground)
                    }))
                    .into_any_element()
            }
            UiNode::Progress {
                value,
                label,
                value_label,
                tone,
            } => {
                let bar = Progress::new("progress-bar")
                    .accessibility_label(label.clone().unwrap_or_else(|| "进度".into()))
                    .w_full()
                    .xsmall()
                    .loading(value.is_none())
                    .value((value.unwrap_or_default() * 100.) as f32)
                    .color(tone_color(tone.as_deref(), self.cx).unwrap_or(theme.primary));
                v_flex()
                    .id(path)
                    .debug_selector(|| "plugin-node:progress".into())
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .children(
                                label
                                    .as_ref()
                                    .map(|label| Label::new(label.clone()).text_xs().font_medium()),
                            )
                            .children(value_label.as_ref().map(|value| {
                                Label::new(value.clone())
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                            })),
                    )
                    .child(bar)
                    .into_any_element()
            }
            UiNode::KeyValue { items } => v_flex()
                .id(path)
                .debug_selector(|| "plugin-node:key-value".into())
                .w_full()
                .min_w_0()
                .gap_1()
                .children(items.iter().enumerate().map(|(index, item)| {
                    h_flex()
                        .id(index)
                        .justify_between()
                        .gap_3()
                        .text_xs()
                        .child(
                            Label::new(item.key.clone())
                                .min_w_0()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            Label::new(item.value.clone())
                                .min_w_0()
                                .when(item.mono == Some(true), |text| {
                                    text.font_family(theme.mono_font_family.clone())
                                })
                                .when_some(
                                    tone_color(item.tone.as_deref(), self.cx),
                                    |text, color| text.text_color(color),
                                ),
                        )
                }))
                .into_any_element(),
            UiNode::Code { content, language } => v_flex()
                .id(path)
                .w_full()
                .min_w_0()
                .gap_1p5()
                .p_2()
                .rounded_md()
                .bg(theme.muted)
                .children(language.as_ref().map(|language| {
                    Label::new(language.clone())
                        .text_xs()
                        .text_color(theme.muted_foreground)
                }))
                .child(super::markdown::code_body(
                    language.as_deref().unwrap_or_default(),
                    &content.clone().into(),
                    Palette::current(self.cx),
                    self.cx,
                ))
                .into_any_element(),
            UiNode::EmptyState { title, description } => v_flex()
                .id(path)
                .w_full()
                .min_w_0()
                .gap_1()
                .py_2()
                .child(Label::new(title.clone()).text_sm().font_medium())
                .children(description.as_ref().map(|description| {
                    Label::new(description.clone())
                        .text_xs()
                        .text_color(theme.muted_foreground)
                }))
                .into_any_element(),
            UiNode::Markdown { content } => div()
                .min_w_0()
                .max_w_full()
                .text_sm()
                .child(
                    TextView::markdown(path, content.clone())
                        .markdown_extensions(MarkdownExtensions::default().raw_html(false))
                        .link(|link, _| {
                            url::Url::parse(link.url.as_str())
                                .ok()
                                .filter(|url| matches!(url.scheme(), "http" | "https"))
                                .map(|_| link.clone())
                        }),
                )
                .into_any_element(),
            UiNode::Button {
                label,
                action_id,
                payload,
                disabled,
                tone,
            } => {
                let slot = self.slot;
                let payload = payload.clone().unwrap_or(Value::Null);
                let plugin = self.plugin.to_owned();
                let action_id = action_id.clone();
                Button::new(path)
                    .outline()
                    .small()
                    .min_w_0()
                    .max_w_full()
                    .self_start()
                    .when(compact, |button| button.xsmall())
                    .when(tone.as_deref() == Some("primary"), |button| {
                        button.primary()
                    })
                    .when(tone.as_deref() == Some("danger"), |button| button.danger())
                    .when(tone.as_deref() == Some("ghost"), |button| button.ghost())
                    .disabled(disabled.unwrap_or(false))
                    .tooltip(label.clone())
                    .accessibility_label(label.clone())
                    .child(Label::new(label.clone()).min_w_0().truncate())
                    .on_click(self.cx.listener(move |view, _, _, cx| {
                        view.plugin_action(
                            &plugin,
                            &action_id,
                            payload.clone(),
                            ("slot", Some(slot)),
                            |_| {},
                            cx,
                        );
                    }))
                    .into_any_element()
            }
            UiNode::Input {
                placeholder,
                action_id,
                value,
                label,
            } => {
                let placeholder = placeholder.as_deref().unwrap_or_default();
                let slot = self.slot;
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
                            .placeholder(placeholder.to_owned())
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
                                    ("slot", Some(slot)),
                                    |_| {},
                                    cx,
                                );
                            }
                        },
                    );
                    PluginInput {
                        action_id: action_id.clone(),
                        declared: value.clone(),
                        placeholder: placeholder.into(),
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
                if input.placeholder != placeholder {
                    input.state.update(self.cx, |input, cx| {
                        input.set_placeholder(placeholder.to_owned(), self.window, cx)
                    });
                    input.placeholder = placeholder.into();
                }
                Input::new(&input.state)
                    .small()
                    .min_w_0()
                    .w_full()
                    .aria_label(SharedString::from(
                        label
                            .as_deref()
                            .filter(|label| !label.is_empty())
                            .or_else(|| (!placeholder.is_empty()).then_some(placeholder))
                            .unwrap_or("插件输入")
                            .to_owned(),
                    ))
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
            UiNode::Switch {
                label,
                checked,
                action_id,
            } => {
                let declared = *checked;
                let local = self
                    .widgets
                    .switches
                    .get(&path)
                    .filter(|(action, previous, _)| action == action_id && *previous == declared)
                    .map(|(_, _, value)| *value);
                if local.is_none() {
                    self.widgets.switches.remove(&path);
                }
                let plugin = self.plugin.to_owned();
                let action = action_id.clone();
                let slot = self.slot;
                div()
                    .id(path.clone())
                    .debug_selector(|| "plugin-node:switch".into())
                    .child(
                        Switch::new("switch")
                            .small()
                            .label(label.clone())
                            .checked(local.unwrap_or(declared))
                            .on_change(self.cx.listener(move |view, next: &bool, _, cx| {
                                let choice = (action.clone(), declared, *next);
                                let owner = plugin.clone();
                                let path = path.clone();
                                view.plugin_action(
                                    &plugin,
                                    &action,
                                    json!({ "checked": next }),
                                    ("slot", Some(slot)),
                                    move |view| {
                                        if let Some(widgets) =
                                            view.plugins.widgets_mut(&owner, slot)
                                        {
                                            widgets.switches.insert(path, choice);
                                        }
                                    },
                                    cx,
                                );
                            })),
                    )
                    .into_any_element()
            }
            UiNode::Segmented {
                options,
                selected,
                action_id,
            } => {
                let (selected, choose) =
                    self.selection(&path, options, selected.as_deref(), action_id);
                let bar = TabBar::new("segmented")
                    .segmented()
                    .small()
                    .min_w_0()
                    .children(options.iter().map(|option| Tab::from(option.label.clone())))
                    .when_some(
                        options
                            .iter()
                            .position(|option| Some(&option.value) == selected.as_ref()),
                        |bar, index| bar.selected_index(index),
                    );
                let options = options.to_vec();
                div()
                    .id(path)
                    .debug_selector(|| "plugin-node:segmented".into())
                    .w_full()
                    .min_w_0()
                    .child(bar.on_click(move |index, _, cx| choose(&options[*index].value, cx)))
                    .into_any_element()
            }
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
            .max_width(px(132.))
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
        let (selected, choose) = self.selection(&path, options, declared, action_id);
        let title: SharedString = options
            .iter()
            .find(|option| Some(&option.value) == selected.as_ref())
            .map_or_else(
                || placeholder.unwrap_or("请选择").to_owned(),
                |option| option.label.clone(),
            )
            .into();
        let menu = format!("plugin/{:?}/{}/{path}", self.slot, self.plugin);
        plugin_dropdown(
            Button::new(path)
                .outline()
                .small()
                .w_full()
                .min_w_0()
                .max_w_full()
                .when(self.slot == PluginSlot::Popover, |button| button.xsmall())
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
                ),
            options.to_vec(),
            selected,
            menu.into(),
            self.cx.weak_entity(),
            choose,
        )
        .into_any_element()
    }

    fn selection(
        &mut self,
        path: &SharedString,
        options: &[SelectOption],
        declared: Option<&str>,
        action_id: &str,
    ) -> (Option<String>, impl Fn(&str, &mut App) + use<>) {
        let (selected, keep_choice) =
            selected_option(options, action_id, declared, self.widgets.selects.get(path));
        if !keep_choice {
            self.widgets.selects.remove(path);
        }
        let selected = selected.map(|option| option.value.clone());
        let current = selected.clone();
        let plugin = self.plugin.to_owned();
        let action = action_id.to_owned();
        let slot = self.slot;
        let declared = declared.map(str::to_owned);
        let path = path.clone();
        let view = self.cx.weak_entity();
        (selected, move |value: &str, cx: &mut App| {
            if let Some(payload) = selection_payload(current.as_deref(), value) {
                let _ = view.update(cx, |view, cx| {
                    let selected_plugin = plugin.clone();
                    let path = path.clone();
                    let selected = SelectChoice {
                        action_id: action.clone(),
                        declared: declared.clone(),
                        value: value.to_owned(),
                    };
                    view.plugin_action(
                        &plugin,
                        &action,
                        payload,
                        ("slot", Some(slot)),
                        move |view| {
                            if let Some(widgets) = view.plugins.widgets_mut(&selected_plugin, slot)
                            {
                                widgets.selects.insert(path, selected);
                            }
                        },
                        cx,
                    );
                });
            }
        })
    }
}

fn plugin_dropdown(
    button: Button,
    options: Vec<SelectOption>,
    selected: Option<String>,
    overlay_key: SharedString,
    view: WeakEntity<TetherWindow>,
    choose: impl Fn(&str, &mut App) + 'static,
) -> impl IntoElement {
    let choose = Rc::new(choose);
    let overlay_view = view.clone();
    let menu_key = overlay_key.clone();
    button
        .dropdown_menu(move |menu, _, cx| {
            TetherWindow::clear_overlay_on_menu_release(view.clone(), menu_key.clone(), cx);
            options.iter().fold(
                menu.min_w(px(144.)).max_w(px(320.)).scrollable(true),
                |menu, option| {
                    let current = selected.as_ref() == Some(&option.value);
                    let value = option.value.clone();
                    let choose = choose.clone();
                    menu.item(
                        PopupMenuItem::new(option.label.clone())
                            .when(current, |item| item.icon(Icon::new(AppIcon::Check)))
                            .on_click(move |_, _, cx| {
                                if !current {
                                    choose(&value, cx);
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
}

fn tone_color(tone: Option<&str>, cx: &App) -> Option<Hsla> {
    let palette = Palette::current(cx);
    match tone {
        Some("accent") => Some(palette.accent),
        Some("info") => Some(palette.tool_verb),
        Some("muted") => Some(palette.text_secondary),
        Some("success") => Some(palette.status_ok),
        Some("warning") => Some(palette.syntax_constant),
        Some("danger") => Some(palette.md_strong),
        _ => None,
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
