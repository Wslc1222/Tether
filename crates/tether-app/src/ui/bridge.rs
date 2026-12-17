mod form;
mod worker;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use gpui_kit::{
    base::{async_util::Receiver, h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        label::Label,
        menu::{DropdownMenu, PopupMenuItem},
        ActiveTheme, Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_bots::{BotConfigField, BotConnectionState, BotDescriptor, BotManager, BotStatus};
use tether_core::TetherRuntime;
use tokio::sync::oneshot;

use self::{
    form::{FieldChange, SavedFieldValue},
    worker::{BotWorker, BridgeUpdate, ConnectionAction},
};
use crate::icons::AppIcon;

use super::{
    icon_button, palette::Palette, settings_card, status_dot, toast::ToastKind, TetherWindow, View,
};

pub(super) struct BridgeStartup {
    worker: BotWorker,
    updates: Receiver<BridgeUpdate>,
    stopped: oneshot::Receiver<()>,
}

#[derive(Default)]
pub(super) struct BridgeState {
    worker: Option<BotWorker>,
    cards: Vec<BotCard>,
    selected: Option<String>,
    advanced: bool,
    pub(super) error: Option<SharedString>,
}

struct BotCard {
    descriptor: BotDescriptor,
    status: BotStatus,
    fields: Option<Vec<FormField>>,
    operation: Option<Operation>,
    problem: Option<SharedString>,
}

struct FormField {
    descriptor: BotConfigField,
    saved: SavedFieldValue,
    input: Entity<InputState>,
}

pub(super) fn connection_appearance(state: BotConnectionState, cx: &App) -> (&'static str, Hsla) {
    let theme = cx.theme();
    match state {
        BotConnectionState::Disconnected => ("未连接", theme.muted_foreground.opacity(0.65)),
        BotConnectionState::LocalReady => ("本地就绪", theme.info),
        BotConnectionState::Connected => ("已连接", Palette::current(cx).status_ok),
        BotConnectionState::Error => ("连接异常", theme.danger),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Load,
    Connection(ConnectionAction),
    Save,
    Clear,
}

impl BridgeStartup {
    pub(super) fn manager(&self) -> Arc<BotManager> {
        self.worker.manager.clone()
    }
}

impl BridgeState {
    pub(super) fn open(runtime: Arc<TetherRuntime>) -> Result<BridgeStartup, SharedString> {
        let manager = BotManager::open_default(runtime)
            .map_err(|error| SharedString::from(format!("打开 Bot 配置失败：{error}")))?;
        BotWorker::start(manager).map_err(|error| format!("启动 Bot 桥接后台失败：{error}").into())
    }

    pub(super) fn manager(&self) -> Option<&BotManager> {
        self.worker.as_ref().map(|worker| worker.manager.as_ref())
    }

    pub(super) fn display_name(&self, id: &str) -> Option<&str> {
        self.cards
            .iter()
            .find(|card| card.descriptor.id == id)
            .map(|card| card.descriptor.display_name.as_ref())
    }

    #[cfg(test)]
    pub(super) fn with_test_bots(descriptors: &[&BotDescriptor]) -> Self {
        Self {
            cards: descriptors
                .iter()
                .map(|&descriptor| BotCard {
                    descriptor: descriptor.clone(),
                    status: BotStatus {
                        bot_id: descriptor.id.to_string(),
                        display_name: descriptor.display_name.to_string(),
                        state: BotConnectionState::Disconnected,
                        detail: None,
                    },
                    fields: None,
                    operation: None,
                    problem: None,
                })
                .collect(),
            ..Self::default()
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn web_bots(
        &self,
    ) -> impl Iterator<Item = (BotDescriptor, BotConnectionState)> + '_ {
        self.cards
            .iter()
            .filter(|card| card.descriptor.web_url.is_some())
            .map(|card| (card.descriptor.clone(), card.status.state))
    }

    fn sync_descriptors(&mut self) {
        let Some(worker) = &self.worker else { return };
        for descriptor in worker.manager.descriptors() {
            let Ok(status) = worker.manager.subscribe_status(&descriptor.id) else {
                continue;
            };
            let status = status.borrow().clone();
            if let Some(card) = self
                .cards
                .iter_mut()
                .find(|card| card.descriptor.id == descriptor.id)
            {
                card.status = status;
            } else {
                self.cards.push(BotCard {
                    descriptor,
                    status,
                    fields: None,
                    operation: None,
                    problem: None,
                });
            }
        }
    }

    fn card_mut(&mut self, id: &str) -> &mut BotCard {
        self.cards
            .iter_mut()
            .find(|card| card.descriptor.id == id)
            .expect("已注册的 Bot 应有对应卡片")
    }

    fn selected_card(&self) -> Option<&BotCard> {
        self.cards
            .iter()
            .find(|card| self.selected.as_deref() == Some(card.descriptor.id.as_ref()))
            .or_else(|| self.cards.first())
    }
}

impl TetherWindow {
    pub(super) fn attach_bridge(
        &mut self,
        startup: Result<BridgeStartup, SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let BridgeStartup {
            worker,
            updates,
            stopped,
        } = match startup {
            Ok(startup) => startup,
            Err(error) => {
                self.bridge.error = Some(error);
                return;
            }
        };
        worker.observe_app_quit(stopped, cx);
        self.bridge.worker = Some(worker);
        self.bridge.sync_descriptors();
        if self.view == View::Settings {
            self.ensure_bridge_loaded(window, cx);
        }
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(update) = updates.recv().await {
                if view
                    .update_in(cx, |view, _, cx| {
                        match update {
                            BridgeUpdate::Registry => view.bridge.sync_descriptors(),
                            BridgeUpdate::Status(status) => {
                                if !view
                                    .bridge
                                    .cards
                                    .iter()
                                    .any(|card| card.descriptor.id == status.bot_id)
                                {
                                    view.bridge.sync_descriptors();
                                }
                                let card = view.bridge.card_mut(&status.bot_id);
                                card.status = status;
                            }
                            BridgeUpdate::Finished(status, action, result) => {
                                let card = view.bridge.card_mut(&status.bot_id);
                                if card.operation == Some(Operation::Connection(action)) {
                                    card.operation = None;
                                    card.problem = None;
                                }
                                card.status = status;
                                if let Err(error) = result {
                                    if action != ConnectionAction::Disconnect
                                        && card.status.state == BotConnectionState::Disconnected
                                    {
                                        card.status.state = BotConnectionState::Error;
                                    }
                                    let message = error.to_string();
                                    if card.status.detail.as_deref() != Some(&message) {
                                        card.problem = Some(message.into());
                                    }
                                    let label = if action == ConnectionAction::Disconnect {
                                        "断开 Bot 失败"
                                    } else {
                                        "连接 Bot 失败"
                                    };
                                    view.toast(ToastKind::Warning, label, cx);
                                } else if action != ConnectionAction::Reconnect {
                                    let label = if action == ConnectionAction::Disconnect {
                                        "已断开 Bot 桥接"
                                    } else if card.status.state == BotConnectionState::Connected {
                                        "Bot 桥接已连接"
                                    } else {
                                        "Bot 桥接已启动"
                                    };
                                    view.toast(ToastKind::Success, label, cx);
                                }
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn ensure_bridge_loaded(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(card) = self.bridge.selected_card().filter(|card| {
            card.fields.is_none() && card.operation.is_none() && card.problem.is_none()
        }) {
            let id = card.descriptor.id.clone();
            self.load_bridge_form(id.as_ref(), window, cx);
        }
    }

    pub(super) fn select_bridge_bot(&mut self, id: &str, window: &Window, cx: &mut Context<Self>) {
        if self.bridge.cards.iter().any(|card| card.descriptor.id == id) {
            self.bridge.selected = Some(id.to_owned());
            self.bridge.advanced = false;
            self.ensure_bridge_loaded(window, cx);
        }
    }

    fn load_bridge_form(&mut self, id: &str, window: &Window, cx: &mut Context<Self>) {
        let manager = self
            .bridge
            .worker
            .as_ref()
            .expect("桥接后台已就绪")
            .manager
            .clone();
        let card = self.bridge.card_mut(id);
        if card.operation.is_some() {
            return;
        }
        card.operation = Some(Operation::Load);
        card.problem = None;
        let id = id.to_owned();
        let load_id = id.clone();
        let load = cx.background_spawn(async move { manager.config(&load_id) });
        cx.spawn_in(window, async move |view, cx| {
            let result = load.await;
            let _ = view.update_in(cx, |view, window, cx| {
                let card = view.bridge.card_mut(&id);
                card.operation = None;
                match result {
                    Ok(snapshot) => {
                        card.fields = Some(
                            card.descriptor
                                .fields
                                .iter()
                                .map(|descriptor| {
                                    let saved =
                                        SavedFieldValue::from_snapshot(descriptor, &snapshot);
                                    let input = cx.new(|cx| {
                                        InputState::new(window, cx)
                                            .masked(descriptor.secret)
                                            .placeholder(saved.placeholder())
                                            .default_value(saved.input_text())
                                    });
                                    cx.subscribe(&input, |_, _, event, cx| {
                                        if matches!(event, InputEvent::Change) {
                                            cx.notify();
                                        }
                                    })
                                    .detach();
                                    FormField {
                                        descriptor: descriptor.clone(),
                                        saved,
                                        input,
                                    }
                                })
                                .collect(),
                        );
                    }
                    Err(error) => card.problem = Some(format!("读取配置失败：{error}").into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_bridge_connection(
        &mut self,
        id: &str,
        action: ConnectionAction,
        cx: &mut Context<Self>,
    ) {
        let card = self.bridge.card_mut(id);
        if card.operation.is_some() {
            return;
        }
        card.problem = None;
        card.operation = Some(Operation::Connection(action));
        if !self
            .bridge
            .worker
            .as_ref()
            .expect("桥接后台已就绪")
            .request(id, action)
        {
            let card = self.bridge.card_mut(id);
            card.operation = None;
            card.problem = Some("Bot 桥接后台已停止".into());
            self.toast(ToastKind::Warning, "Bot 桥接后台已停止", cx);
        }
        cx.notify();
    }

    fn write_bridge_config(
        &mut self,
        id: &str,
        clear: Option<&BotConfigField>,
        connect: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let card = self.bridge.card_mut(id);
        let Some(fields) = card.fields.as_ref().filter(|_| card.operation.is_none()) else {
            return;
        };
        let mut changes = Vec::new();
        if let Some(field) = clear {
            changes.push(FieldChange::clear(field));
        } else {
            for field in fields {
                match FieldChange::from_input(
                    &field.descriptor,
                    &field.saved,
                    &field.input.read(cx).value(),
                ) {
                    Ok(change) => changes.extend(change),
                    Err(error) => {
                        card.problem = Some(error.into());
                        self.toast(ToastKind::Warning, "请检查 Bot 配置", cx);
                        return;
                    }
                }
            }
        }
        card.problem = None;
        if changes.is_empty() {
            if connect {
                self.set_bridge_connection(id, ConnectionAction::Connect, cx);
            }
            return;
        }

        card.operation = Some(if clear.is_some() {
            Operation::Clear
        } else {
            Operation::Save
        });
        let manager = self
            .bridge
            .worker
            .as_ref()
            .expect("桥接后台已就绪")
            .manager
            .clone();
        let clearing = clear.is_some();
        let id = id.to_owned();
        let save_id = id.clone();
        let save = cx.background_spawn(async move {
            let mut applied = Vec::new();
            let result = changes.into_iter().try_for_each(|change| {
                let field_id = change.field.id.clone();
                applied.push((field_id, change.save(&manager, &save_id)?));
                Ok::<_, tether_bots::BotError>(())
            });
            (applied, result)
        });
        cx.spawn_in(window, async move |view, cx| {
            let (applied, result) = save.await;
            let _ = view.update_in(cx, |view, window, cx| {
                let card = view.bridge.card_mut(&id);
                let fields = card.fields.as_mut().expect("配置表单已加载");
                for (field_id, saved) in applied {
                    let field = fields
                        .iter_mut()
                        .find(|field| field.descriptor.id == field_id)
                        .expect("已保存的配置字段应在表单中");
                    field.input.update(cx, |input, cx| {
                        input.set_value(saved.input_text(), window, cx);
                        input.set_placeholder(saved.placeholder(), window, cx);
                    });
                    field.saved = saved;
                }
                card.operation = None;
                match result {
                    Ok(()) if connect => {
                        view.set_bridge_connection(&id, ConnectionAction::Connect, cx)
                    }
                    Ok(()) if clearing => view.toast(ToastKind::Success, "已清除密钥", cx),
                    Ok(()) => view.toast(ToastKind::Success, "已保存 Bot 配置", cx),
                    Err(error) => {
                        card.problem = Some(error.to_string().into());
                        let label = if clearing {
                            "清除密钥失败"
                        } else {
                            "保存配置失败"
                        };
                        view.toast(ToastKind::Warning, label, cx);
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn bridge_section(&self, cx: &Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let selected = self.bridge.selected_card();
        let notice = if let Some(error) = self.startup_error.as_ref().or(self.bridge.error.as_ref())
        {
            Some((error.clone(), cx.theme().danger))
        } else if self.bridge.worker.is_none() {
            Some(("正在启动 Bot 桥接…".into(), palette.text_secondary))
        } else if selected.is_none() {
            Some(("尚未注册 Bot".into(), palette.text_secondary))
        } else {
            None
        };
        settings_card(palette)
            .w_full()
            .child(Label::new("Bot 桥接").text_size(px(20.)).font_semibold())
            .children(
                notice.map(|(message, color)| Label::new(message).text_sm().text_color(color)),
            )
            .children(selected.map(|card| self.bridge_card(card, cx)))
    }

    fn bridge_card(&self, card: &BotCard, cx: &Context<Self>) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let id = card.descriptor.id.to_string();
        let (status, color) = connection_appearance(card.status.state, cx);
        let can_disconnect = matches!(
            card.status.state,
            BotConnectionState::Connected | BotConnectionState::LocalReady
        ) || self
            .bridge
            .manager()
            .is_some_and(|manager| manager.auto_connect(&id));
        let busy = card.operation.is_some();
        let display_name = card.descriptor.display_name.to_string();
        let bots: Vec<_> = self
            .bridge
            .cards
            .iter()
            .map(|card| card.descriptor.clone())
            .collect();
        let view = cx.weak_entity();
        let fields = card.fields.as_deref().unwrap_or_default();
        let has_optional = fields.iter().any(|field| !field.descriptor.required);
        let visible = fields
            .iter()
            .filter(|field| field.descriptor.required || self.bridge.advanced);
        let saved_secrets: Vec<_> = visible
            .clone()
            .filter(|field| matches!(field.saved, SavedFieldValue::Secret { configured: true }))
            .map(|field| field.descriptor.clone())
            .collect();
        let badge_field = saved_secrets.last().map(|field| &field.id);
        let changed = fields.iter().any(|field| {
            let input = field.input.read(cx).value();
            input.as_str() != field.saved.input_text()
        });
        let picker_id = id.clone();
        let load_id = id.clone();
        let save_id = id.clone();
        v_flex()
            .id(SharedString::from(id.clone()))
            .gap(px(12.))
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                Label::new("Bot")
                                    .text_sm()
                                    .text_color(palette.text_secondary),
                            )
                            .when(
                                card.status.state != BotConnectionState::Disconnected,
                                |el| {
                                    el.child(
                                        h_flex().gap_1p5().child(status_dot(color)).child(
                                            Label::new(status)
                                                .text_xs()
                                                .text_color(palette.text_secondary),
                                        ),
                                    )
                                },
                            ),
                    )
                    .child(
                        Button::new("bot-picker")
                            .outline()
                            .w_full()
                            .h(px(36.))
                            .bg(palette.soft_bg)
                            .border_color(palette.hairline)
                            .accessibility_label(format!("Bot，{display_name}"))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .gap_2()
                                    .child(Label::new(display_name).text_sm().min_w_0().truncate())
                                    .child(
                                        Icon::new(AppIcon::ChevronDown)
                                            .size(px(14.))
                                            .text_color(palette.text_secondary),
                                    ),
                            )
                            .dropdown_menu(move |menu, _, _| {
                                bots.iter().fold(menu.min_w(px(180.)), |menu, bot| {
                                    let view = view.clone();
                                    let target = bot.id.to_string();
                                    menu.item(
                                        PopupMenuItem::new(bot.display_name.to_string())
                                            .when(picker_id == target, |item| {
                                                item.icon(Icon::new(AppIcon::Check))
                                            })
                                            .on_click(move |_, window, cx| {
                                                let _ = view.update(cx, |view, cx| {
                                                    view.bridge.selected = Some(target.clone());
                                                    view.bridge.advanced = false;
                                                    view.ensure_bridge_loaded(window, cx);
                                                    cx.notify();
                                                });
                                            }),
                                    )
                                })
                            }),
                    ),
            )
            .children(visible.map(|field| {
                let badge =
                    (badge_field == Some(&field.descriptor.id)).then_some(saved_secrets.as_slice());
                self.bridge_field(card, field, badge, cx)
            }))
            .when(card.operation == Some(Operation::Load), |el| {
                el.child(
                    Label::new("正在读取配置…")
                        .text_sm()
                        .text_color(palette.text_secondary),
                )
            })
            .children(card.status.detail.as_ref().map(|detail| {
                Label::new(detail.clone())
                    .text_sm()
                    .text_color(palette.text_secondary)
            }))
            .children(card.problem.as_ref().map(|problem| {
                Label::new(problem.clone())
                    .text_sm()
                    .text_color(cx.theme().danger)
            }))
            .when(card.fields.is_none() && !busy, |el| {
                el.child(
                    Button::new("retry-config")
                        .outline()
                        .small()
                        .label("重新读取配置")
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.load_bridge_form(&load_id, window, cx)
                        })),
                )
            })
            .child(
                h_flex()
                    .min_w_0()
                    .pt_5()
                    .gap_2()
                    .child(div().flex_1().min_w_0().when(has_optional, |el| {
                        el.child(
                            icon_button("bridge-advanced", AppIcon::Ellipsis, "更多配置")
                                .toggled(self.bridge.advanced)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.bridge.advanced = !view.bridge.advanced;
                                    cx.notify();
                                })),
                        )
                    }))
                    .when(changed && card.operation != Some(Operation::Save), |el| {
                        el.child(
                            Button::new("save-config")
                                .ghost()
                                .h(px(34.))
                                .label("保存")
                                .disabled(busy)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.write_bridge_config(&save_id, None, false, window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("connection")
                            .when(can_disconnect, |button| button.outline())
                            .when(!can_disconnect, |button| button.primary())
                            .min_w(px(88.))
                            .h(px(34.))
                            .label(match card.operation {
                                Some(Operation::Save) => "正在保存…",
                                Some(Operation::Connection(
                                    ConnectionAction::Connect | ConnectionAction::Reconnect,
                                )) => "正在连接…",
                                Some(Operation::Connection(ConnectionAction::Disconnect)) => {
                                    "正在断开…"
                                }
                                _ if can_disconnect => "断开",
                                _ => "连接",
                            })
                            .disabled(busy || (!can_disconnect && card.fields.is_none()))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                if can_disconnect {
                                    view.set_bridge_connection(
                                        &id,
                                        ConnectionAction::Disconnect,
                                        cx,
                                    );
                                } else {
                                    view.write_bridge_config(&id, None, true, window, cx);
                                }
                            })),
                    ),
            )
    }

    fn bridge_field(
        &self,
        card: &BotCard,
        field: &FormField,
        saved_secrets: Option<&[BotConfigField]>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let id = card.descriptor.id.to_string();
        let descriptor = &field.descriptor;
        let busy = card.operation.is_some();
        let view = cx.weak_entity();
        v_flex()
            .id(SharedString::from(descriptor.id.to_string()))
            .gap(px(6.))
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .justify_between()
                    .child(
                        Label::new(descriptor.label.to_string())
                            .min_w_0()
                            .text_sm()
                            .text_color(palette.text_secondary),
                    )
                    .children(saved_secrets.map(|secrets| {
                        let secrets = secrets.to_vec();
                        Button::new("saved-secret")
                            .outline()
                            .small()
                            .h(px(28.))
                            .icon(Icon::new(AppIcon::LockKeyhole))
                            .label("管理钥匙串")
                            .tooltip("查看可清除的已保存密钥")
                            .child(Icon::new(AppIcon::ChevronDown).size(px(12.)))
                            .disabled(busy)
                            .dropdown_menu(move |menu, _, _| {
                                secrets.iter().fold(menu, |menu, secret| {
                                    let secret = secret.clone();
                                    let id = id.clone();
                                    let view = view.clone();
                                    menu.item(
                                        PopupMenuItem::new(format!("清除{}", secret.label))
                                            .danger()
                                            .on_click(move |_, window, cx| {
                                                let _ = view.update(cx, |view, cx| {
                                                    view.write_bridge_config(
                                                        &id,
                                                        Some(&secret),
                                                        false,
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            }),
                                    )
                                })
                            })
                    })),
            )
            .child(
                Styled::h(Input::new(&field.input), px(32.))
                    .w_full()
                    .min_w_0()
                    .bg(palette.canvas_bg)
                    .disabled(busy)
                    .aria_label(descriptor.label.to_string()),
            )
    }
}
