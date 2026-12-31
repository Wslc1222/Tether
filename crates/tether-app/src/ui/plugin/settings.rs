use std::collections::{BTreeMap, HashMap};

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::{Input, InputState, Textarea, TextareaState},
        label::Label,
        switch::Switch,
        ActiveTheme, Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use serde_json::{Number, Value};
use tether_plugins::{PluginSlot, SelectOption, SettingFieldSpec, SettingKind};

use super::{plugin_dropdown, TetherWindow, ToastKind};
use crate::{
    icons::AppIcon,
    ui::{palette::Palette, pill, settings_card},
};

#[derive(Default)]
pub(super) struct PluginSettingsForm {
    pub(super) inputs: HashMap<String, (Option<Value>, SettingsInput)>,
    pub(super) choices: BTreeMap<String, Value>,
    pending: bool,
}

pub(super) enum SettingsInput {
    Line(Entity<InputState>),
    Multiline(Entity<TextareaState>),
}

enum SettingsOperation {
    Save(BTreeMap<String, Value>),
    Clear(String),
}

pub(super) fn field_options(
    field: &SettingFieldSpec,
    state: &crate::state::ConsoleState,
    bots: Option<&tether_bots::BotManager>,
) -> Vec<SelectOption> {
    match field.kind {
        SettingKind::Bot => bots
            .map(|m| {
                m.descriptors()
                    .into_iter()
                    .map(|d| SelectOption {
                        value: d.id.into_owned(),
                        label: d.display_name.into_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        SettingKind::Runner => state
            .runners
            .iter()
            .map(|runner| SelectOption {
                value: runner.id.clone(),
                label: runner.display_name.clone(),
            })
            .collect(),
        SettingKind::Workspace => state
            .workspaces
            .iter()
            .map(|workspace| SelectOption {
                value: workspace.id.clone(),
                label: workspace.name.clone(),
            })
            .collect(),
        _ => field.options.clone().unwrap_or_default(),
    }
}
impl TetherWindow {
    pub(in crate::ui) fn plugin_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let workspace = self.plugin_markdown_workspace();
        let palette = Palette::current(cx);
        let right_panel_triggers = &self.plugins.right_panel_triggers;
        let popover_triggers = &self.plugins.popover_triggers;
        let target = self.settings_plugin_target.take();
        let mut groups = self
            .plugins
            .cards
            .values_mut()
            .filter_map(|card| {
                let snapshot = card.snapshot.clone();
                let manifest = &snapshot.manifest;
                let mut custom = card.render_slot(
                    PluginSlot::SettingsSection,
                    false,
                    workspace.as_deref(),
                    &self.state,
                    &self.thumbnails,
                    right_panel_triggers,
                    popover_triggers,
                    None,
                    &mut None,
                    window,
                    cx,
                );
                if manifest.settings.is_empty() && custom.is_none() {
                    return None;
                }
                let id = &manifest.id;
                let anchor = (target.as_ref() == Some(id)).then(|| {
                    let anchor = ScrollAnchor::for_handle(self.settings_scroll.clone());
                    anchor.scroll_to(window, cx);
                    window.on_next_frame(|window, _| window.refresh());
                    anchor
                });
                let top = manifest.settings_section_position
                    == tether_plugins::manifest::SettingsSectionPosition::Top;
                let fields = manifest
                    .settings
                    .iter()
                    .map(|field| {
                        let options = field_options(field, &self.state, self.bridge.manager());
                        card.settings.field(
                            Some(id),
                            field,
                            snapshot.settings_values.get(&field.key),
                            options,
                            window,
                            cx,
                        )
                    })
                    .collect::<Vec<_>>();
                let pending = card.settings.pending;
                let save_id = id.clone();
                let selector = format!("plugin-settings-save:{id}");
                Some(
                    v_flex()
                        .id(SharedString::from(id.clone()))
                        .anchor_scroll(anchor)
                        .gap_3()
                        .pt_3()
                        .border_t_1()
                        .border_color(palette.hairline)
                        .child(Label::new(manifest.name.clone()).text_sm().font_semibold())
                        .when(top, |group| group.children(custom.take()))
                        .when(top && !fields.is_empty(), |group| {
                            group.child(div().h(px(1.)).bg(palette.hairline))
                        })
                        .children(fields)
                        .when(!manifest.settings.is_empty(), |group| {
                            group.child(
                                Button::new("save-settings")
                                    .debug_selector(move || selector.clone())
                                    .primary()
                                    .small()
                                    .self_start()
                                    .disabled(pending)
                                    .label(if pending {
                                        "正在保存…"
                                    } else {
                                        "保存设置"
                                    })
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.save_plugin_settings(&save_id, cx)
                                    })),
                            )
                        })
                        .children(custom),
                )
            })
            .peekable();
        groups.peek()?;
        Some(
            settings_card(palette)
                .child(Label::new("插件设置").text_size(px(20.)).font_semibold())
                .children(groups),
        )
    }

    fn save_plugin_settings(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(card) = self
            .plugins
            .cards
            .get(id)
            .filter(|card| !card.settings.pending)
        else {
            return;
        };
        let mut values = card.settings.choices.clone();
        for field in &card.snapshot.manifest.settings {
            if let Some((saved, input)) = card.settings.inputs.get(&field.key) {
                let value = match input {
                    SettingsInput::Line(input) => input.read(cx).value(),
                    SettingsInput::Multiline(input) => input.read(cx).value(),
                };
                if value.is_empty() && (field.secret || saved.is_none()) {
                    continue;
                }
                let value = if field.kind == SettingKind::Number {
                    if value.trim().is_empty() && saved.is_none() {
                        continue;
                    }
                    let number = value.trim().parse::<f64>().ok().and_then(Number::from_f64);
                    let Some(number) = number else {
                        self.toast(
                            ToastKind::Warning,
                            format!("「{}」需要有效数字", field.label),
                            cx,
                        );
                        return;
                    };
                    Value::Number(number)
                } else {
                    Value::String(value.to_string())
                };
                let changed = if field.kind == SettingKind::Number {
                    saved.as_ref().and_then(Value::as_f64) != value.as_f64()
                } else {
                    field.secret || saved.as_ref() != Some(&value)
                };
                if changed {
                    values.insert(field.key.clone(), value);
                }
            }
        }
        // 宿主以清单和当前运行时列表校验完整设置，包括范围、步长与动态选项。
        self.update_plugin_settings(id, SettingsOperation::Save(values), cx);
    }

    fn update_plugin_settings(
        &mut self,
        id: &str,
        operation: SettingsOperation,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = self
            .plugins
            .cards
            .get_mut(id)
            .filter(|card| !card.settings.pending)
        else {
            return;
        };
        let (reply, cleared) = match operation {
            SettingsOperation::Save(values) => (
                self.plugins
                    .worker
                    .as_ref()
                    .and_then(|worker| worker.save_plugin_settings(id.into(), values)),
                None,
            ),
            SettingsOperation::Clear(key) => (
                self.plugins
                    .worker
                    .as_ref()
                    .and_then(|worker| worker.clear_plugin_setting(id.into(), key.clone())),
                Some(key),
            ),
        };
        let Some(reply) = reply else {
            self.toast(ToastKind::Warning, "插件后台不可用", cx);
            return;
        };
        card.settings.pending = true;
        let id = id.to_owned();
        cx.spawn(async move |view, cx| {
            let result = reply.await;
            let _ = view.update(cx, |view, cx| {
                if let Some(card) = view.plugins.cards.get_mut(&id) {
                    card.settings.pending = false;
                    if matches!(&result, Ok(Ok(()))) {
                        if let Some(key) = &cleared {
                            card.settings.inputs.remove(key);
                        } else {
                            card.settings = PluginSettingsForm::default();
                        }
                    }
                }
                match result {
                    Ok(Ok(())) => view.toast(
                        ToastKind::Success,
                        if cleared.is_some() {
                            "已清除设置"
                        } else {
                            "已保存插件设置"
                        },
                        cx,
                    ),
                    Ok(Err(error)) => view.toast(ToastKind::Warning, error, cx),
                    Err(_) => view.toast(ToastKind::Warning, "插件后台已停止", cx),
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl PluginSettingsForm {
    pub(super) fn field(
        &mut self,
        plugin: Option<&str>,
        field: &SettingFieldSpec,
        saved: Option<&Value>,
        options: Vec<SelectOption>,
        window: &mut Window,
        cx: &mut Context<TetherWindow>,
    ) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let key = &field.key;
        let label = if field.required {
            format!("{}（必填）", field.label)
        } else {
            field.label.clone()
        };
        let selector = format!("plugin-setting:{}:{key}", plugin.unwrap_or("dialog"));
        let value = self.choices.get(key).or(saved);
        let disabled = self.pending;
        let owner = plugin.map(str::to_owned);
        let changed_key = key.clone();
        let view = cx.weak_entity();
        let change = move |value: Value, cx: &mut App| {
            let _ = view.update(cx, |view, cx| {
                let form = match &owner {
                    Some(id) => view
                        .plugins
                        .cards
                        .get_mut(id)
                        .map(|card| &mut card.settings),
                    None => view.plugins.dialog.as_mut().map(|dialog| &mut dialog.form),
                };
                if let Some(form) = form {
                    form.choices.insert(changed_key.clone(), value);
                    cx.notify();
                }
            });
        };
        let control = match field.kind {
            SettingKind::Boolean => Switch::new("switch")
                .small()
                .label(label.clone())
                .disabled(disabled)
                .checked(value.and_then(Value::as_bool).unwrap_or(false))
                .on_change(move |checked, _, cx| change(Value::Bool(*checked), cx))
                .into_any_element(),
            SettingKind::Select
            | SettingKind::Bot
            | SettingKind::Runner
            | SettingKind::Workspace => {
                let selected = value.and_then(Value::as_str);
                let title = options
                    .iter()
                    .find(|option| Some(option.value.as_str()) == selected)
                    .map(|option| option.label.as_str())
                    .or(field.placeholder.as_deref())
                    .unwrap_or(if options.is_empty() {
                        "暂无选项"
                    } else {
                        "请选择"
                    });
                let button_selector = format!("{selector}:select");
                plugin_dropdown(
                    Button::new("selection")
                        .debug_selector(move || button_selector.clone())
                        .outline()
                        .small()
                        .w_full()
                        .disabled(disabled || options.is_empty())
                        .accessibility_label(label.clone())
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .justify_between()
                                .child(Label::new(title.to_owned()).min_w_0().truncate())
                                .child(
                                    Icon::new(AppIcon::ChevronDown)
                                        .size(px(14.))
                                        .flex_shrink_0(),
                                ),
                        ),
                    options,
                    selected.map(str::to_owned),
                    selector.clone().into(),
                    cx.weak_entity(),
                    move |value, cx| change(Value::String(value.to_owned()), cx),
                )
                .into_any_element()
            }
            SettingKind::Text | SettingKind::Textarea | SettingKind::Number => {
                if self
                    .inputs
                    .get(key)
                    .is_some_and(|(previous, _)| previous.as_ref() != saved)
                {
                    self.inputs.remove(key);
                }
                let (_, state) = self.inputs.entry(key.clone()).or_insert_with(|| {
                    let initial = if field.secret {
                        String::new()
                    } else {
                        saved.map_or_else(String::new, |value| {
                            value
                                .as_str()
                                .map_or_else(|| value.to_string(), str::to_owned)
                        })
                    };
                    let placeholder = field.placeholder.clone().unwrap_or_default();
                    let input = if field.kind == SettingKind::Textarea {
                        SettingsInput::Multiline(cx.new(|cx| {
                            TextareaState::new(window, cx)
                                .auto_grow(3, 8)
                                .placeholder(placeholder)
                                .default_value(initial)
                        }))
                    } else {
                        SettingsInput::Line(cx.new(|cx| {
                            InputState::new(window, cx)
                                .masked(field.secret)
                                .placeholder(placeholder)
                                .default_value(initial)
                        }))
                    };
                    (saved.cloned(), input)
                });
                match state {
                    SettingsInput::Multiline(state) => Textarea::new(state)
                        .w_full()
                        .aria_label(label.clone())
                        .disabled(disabled)
                        .into_any_element(),
                    SettingsInput::Line(state) => Input::new(state)
                        .small()
                        .w_full()
                        .aria_label(label.clone())
                        .disabled(disabled)
                        .into_any_element(),
                }
            }
        };
        let configured =
            plugin.is_some() && field.secret && saved.and_then(Value::as_bool) == Some(true);
        let (owner, clear_key) = (plugin.unwrap_or_default().to_owned(), key.clone());
        let clear_selector = format!("plugin-setting-clear:{owner}:{key}");
        v_flex()
            .id(SharedString::from(key.clone()))
            .debug_selector(move || selector.clone())
            .gap_1p5()
            .when(field.kind != SettingKind::Boolean, |row| {
                row.child(Label::new(label).text_sm().font_medium())
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(control))
                    .when(configured, |row| {
                        row.child(pill("已配置", cx).flex_shrink_0()).child(
                            Button::new("clear-secret")
                                .debug_selector(move || clear_selector.clone())
                                .ghost()
                                .xsmall()
                                .label("清除")
                                .disabled(disabled)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.update_plugin_settings(
                                        &owner,
                                        SettingsOperation::Clear(clear_key.clone()),
                                        cx,
                                    )
                                })),
                        )
                    }),
            )
            .children(
                field
                    .description
                    .as_ref()
                    .map(|text| Label::new(text.clone()).text_xs().text_color(muted)),
            )
    }
}
