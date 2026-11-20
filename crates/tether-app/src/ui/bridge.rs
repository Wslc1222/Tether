mod form;
mod worker;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use gpui_kit::{
    base::{async_util::Receiver, h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        label::Label,
        ActiveTheme, Disableable, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_brains::{
    BrainConfigField, BrainConnectionState, BrainDescriptor, BrainManager, BrainStatus,
};
use tether_core::TetherRuntime;
use tokio::sync::oneshot;

use self::{
    form::{FieldChange, SavedFieldValue},
    worker::{BrainWorker, BridgeUpdate, ConnectionAction},
};
use super::{details, pill, status_dot, TetherWindow, View};

pub(super) struct BridgeStartup {
    worker: BrainWorker,
    updates: Receiver<BridgeUpdate>,
    stopped: oneshot::Receiver<()>,
}

#[derive(Default)]
pub(super) struct BridgeState {
    worker: Option<BrainWorker>,
    cards: Vec<BrainCard>,
    pub(super) error: Option<SharedString>,
}

struct BrainCard {
    descriptor: &'static BrainDescriptor,
    status: BrainStatus,
    fields: Option<Vec<FormField>>,
    operation: Option<Operation>,
    problem: Option<SharedString>,
}

struct FormField {
    descriptor: &'static BrainConfigField,
    saved: SavedFieldValue,
    input: Entity<InputState>,
}

pub(super) fn connection_appearance(state: BrainConnectionState, cx: &App) -> (&'static str, Hsla) {
    let theme = cx.theme();
    match state {
        BrainConnectionState::Disconnected => ("未连接", theme.muted_foreground),
        BrainConnectionState::LocalReady => ("本地就绪", theme.info),
        BrainConnectionState::Connected => ("已连接", theme.success),
        BrainConnectionState::Error => ("连接异常", theme.danger),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Load,
    Connection(ConnectionAction),
    Save,
    Clear(&'static str),
}

impl BridgeState {
    pub(super) fn open(runtime: Arc<TetherRuntime>) -> Result<BridgeStartup, SharedString> {
        let manager = BrainManager::open_default(runtime)
            .map_err(|error| SharedString::from(format!("打开大脑配置失败：{error}")))?;
        BrainWorker::start(manager).map_err(|error| format!("启动大脑桥接后台失败：{error}").into())
    }

    pub(super) fn manager(&self) -> Option<&BrainManager> {
        self.worker.as_ref().map(|worker| worker.manager.as_ref())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn web_brains(
        &self,
    ) -> impl Iterator<Item = (&'static BrainDescriptor, BrainConnectionState)> + '_ {
        self.cards
            .iter()
            .filter(|card| card.descriptor.web_url.is_some())
            .map(|card| (card.descriptor, card.status.state))
    }

    fn card_mut(&mut self, id: &str) -> &mut BrainCard {
        self.cards
            .iter_mut()
            .find(|card| card.descriptor.id == id)
            .expect("已注册的大脑应有对应卡片")
    }
}

impl TetherWindow {
    pub(super) fn show_bridge(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.show_view(View::Bridge, cx);
        self.load_bridge_forms(window, cx);
    }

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
        let statuses = worker.manager.statuses();
        self.bridge.cards = worker
            .manager
            .descriptors()
            .into_iter()
            .map(|descriptor| BrainCard {
                descriptor,
                status: statuses
                    .iter()
                    .find(|status| status.brain_id == descriptor.id)
                    .expect("已注册的大脑应有对应状态")
                    .clone(),
                fields: None,
                operation: None,
                problem: None,
            })
            .collect();
        worker.observe_app_quit(stopped, cx);
        self.bridge.worker = Some(worker);
        if self.view == View::Bridge {
            self.load_bridge_forms(window, cx);
        }
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(update) = updates.recv().await {
                if view
                    .update_in(cx, |view, _, cx| {
                        match update {
                            BridgeUpdate::Status(status) => {
                                let card = view.bridge.card_mut(&status.brain_id);
                                card.status = status;
                            }
                            BridgeUpdate::Finished(status, action, result) => {
                                let card = view.bridge.card_mut(&status.brain_id);
                                if card.operation == Some(Operation::Connection(action)) {
                                    card.operation = None;
                                    card.problem = None;
                                }
                                card.status = status;
                                if let Err(error) = result {
                                    if action != ConnectionAction::Disconnect
                                        && card.status.state == BrainConnectionState::Disconnected
                                    {
                                        card.status.state = BrainConnectionState::Error;
                                    }
                                    let message = error.to_string();
                                    if card.status.detail.as_deref() != Some(&message) {
                                        card.problem = Some(message.into());
                                    }
                                    view.feedback = Some(
                                        if action == ConnectionAction::Disconnect {
                                            "断开大脑失败".into()
                                        } else {
                                            "连接大脑失败".into()
                                        },
                                    );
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

    pub(super) fn load_bridge_forms(&mut self, window: &Window, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .bridge
            .cards
            .iter()
            .filter(|card| {
                card.fields.is_none() && card.operation.is_none() && card.problem.is_none()
            })
            .map(|card| card.descriptor.id)
            .collect();
        for id in ids {
            self.load_bridge_form(id, window, cx);
        }
    }

    fn load_bridge_form(&mut self, id: &'static str, window: &Window, cx: &mut Context<Self>) {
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
        let load = cx.background_spawn(async move { manager.config(id) });
        cx.spawn_in(window, async move |view, cx| {
            let result = load.await;
            let _ = view.update_in(cx, |view, window, cx| {
                let card = view.bridge.card_mut(id);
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
                                            .default_value(saved.input_text())
                                    });
                                    FormField {
                                        descriptor,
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
        id: &'static str,
        action: ConnectionAction,
        cx: &mut Context<Self>,
    ) {
        let card = self.bridge.card_mut(id);
        if card.operation.is_some() {
            return;
        }
        card.problem = None;
        card.operation = Some(Operation::Connection(action));
        self.feedback = None;
        if !self
            .bridge
            .worker
            .as_ref()
            .expect("桥接后台已就绪")
            .request(id, action)
        {
            let card = self.bridge.card_mut(id);
            card.operation = None;
            card.problem = Some("大脑桥接后台已停止".into());
        }
        cx.notify();
    }

    fn write_bridge_config(
        &mut self,
        id: &'static str,
        clear: Option<&'static BrainConfigField>,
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
                    field.descriptor,
                    &field.saved,
                    &field.input.read(cx).value(),
                ) {
                    Ok(change) => changes.extend(change),
                    Err(error) => {
                        card.problem = Some(error.into());
                        self.feedback = Some("请检查大脑配置".into());
                        cx.notify();
                        return;
                    }
                }
            }
        }
        card.problem = None;
        if changes.is_empty() {
            self.feedback = Some("配置无更改".into());
            cx.notify();
            return;
        }

        card.operation = Some(clear.map_or(Operation::Save, |field| Operation::Clear(field.id)));
        self.feedback = None;
        let manager = self
            .bridge
            .worker
            .as_ref()
            .expect("桥接后台已就绪")
            .manager
            .clone();
        let save = cx.background_spawn(async move {
            let mut applied = Vec::new();
            let result = changes.into_iter().try_for_each(|change| {
                let field_id = change.field.id;
                applied.push((field_id, change.save(&manager, id)?));
                Ok::<_, tether_brains::BrainError>(())
            });
            (applied, result)
        });
        cx.spawn_in(window, async move |view, cx| {
            let (applied, result) = save.await;
            let _ = view.update_in(cx, |view, window, cx| {
                let card = view.bridge.card_mut(id);
                let fields = card.fields.as_mut().expect("配置表单已加载");
                for (field_id, saved) in applied {
                    let field = fields
                        .iter_mut()
                        .find(|field| field.descriptor.id == field_id)
                        .expect("已保存的配置字段应在表单中");
                    field.input.update(cx, |input, cx| {
                        input.set_value(saved.input_text(), window, cx);
                    });
                    field.saved = saved;
                }
                card.operation = None;
                view.feedback = Some(match result {
                    Ok(()) if clear.is_some() => "已清除密钥".into(),
                    Ok(()) => "已保存大脑配置".into(),
                    Err(error) => {
                        card.problem = Some(error.to_string().into());
                        if clear.is_some() {
                            "清除密钥失败".into()
                        } else {
                            "保存配置失败".into()
                        }
                    }
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn bridge(&self, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let notice = if let Some(error) = self.startup_error.as_ref().or(self.bridge.error.as_ref())
        {
            Some((error.clone(), theme.danger))
        } else if self.bridge.worker.is_none() {
            Some(("正在启动大脑桥接…".into(), theme.muted_foreground))
        } else if self.bridge.cards.is_empty() {
            Some(("尚未注册大脑".into(), theme.muted_foreground))
        } else {
            None
        };
        details().py_6().child(
            v_flex()
                .w_full()
                .max_w(px(680.))
                .mx_auto()
                .gap_4()
                .child(
                    h_flex()
                        .flex_wrap()
                        .justify_between()
                        .gap_2()
                        .text_xs()
                        .child(
                            Label::new("通过 MCP 接入远程大脑，会话可在左侧打开并续聊。")
                                .text_sm()
                                .text_color(theme.muted_foreground),
                        )
                        .children(self.bridge_indicator(cx)),
                )
                .children(
                    notice.map(|(message, color)| Label::new(message).text_sm().text_color(color)),
                )
                .children(
                    self.bridge
                        .cards
                        .iter()
                        .map(|card| self.bridge_card(card, cx)),
                ),
        )
    }

    fn bridge_card(&self, card: &BrainCard, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let id = card.descriptor.id;
        let (label, color) = connection_appearance(card.status.state, cx);
        let active = matches!(
            card.status.state,
            BrainConnectionState::Connected | BrainConnectionState::LocalReady
        );
        let can_disconnect = active
            || self
                .bridge
                .manager()
                .is_some_and(|manager| manager.auto_connect(id));
        let (action, button) = if can_disconnect {
            (
                ConnectionAction::Disconnect,
                Button::new("connection").outline(),
            )
        } else {
            (
                ConnectionAction::Connect,
                Button::new("connection").primary(),
            )
        };
        let busy = card.operation.is_some();
        v_flex()
            .id(id)
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Label::new(card.descriptor.display_name)
                                    .text_base()
                                    .font_semibold(),
                            )
                            .child(
                                h_flex().gap_1p5().child(status_dot(color)).child(
                                    Label::new(label)
                                        .text_xs()
                                        .text_color(theme.muted_foreground),
                                ),
                            ),
                    )
                    .child(
                        button
                            .small()
                            .label(match card.operation {
                                Some(Operation::Connection(ConnectionAction::Connect)) => {
                                    "正在连接…"
                                }
                                Some(Operation::Connection(ConnectionAction::Disconnect)) => {
                                    "正在断开…"
                                }
                                _ if can_disconnect => "断开",
                                _ => "连接",
                            })
                            .disabled(busy || (!can_disconnect && card.fields.is_none()))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.set_bridge_connection(id, action, cx)
                            })),
                    ),
            )
            .children(card.status.detail.as_ref().map(|detail| {
                Label::new(detail.clone())
                    .text_sm()
                    .text_color(theme.muted_foreground)
            }))
            .children(card.problem.as_ref().map(|problem| {
                Label::new(problem.clone())
                    .text_sm()
                    .text_color(theme.danger)
            }))
            .when(card.operation == Some(Operation::Load), |this| {
                this.child(
                    Label::new("正在读取配置…")
                        .text_sm()
                        .text_color(theme.muted_foreground),
                )
            })
            .when(card.fields.is_none() && !busy, |this| {
                this.child(
                    Button::new("retry-config")
                        .outline()
                        .small()
                        .label("重新读取配置")
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.load_bridge_form(id, window, cx)
                        })),
                )
            })
            .children(
                card.fields
                    .as_ref()
                    .filter(|fields| !fields.is_empty())
                    .map(|fields| {
                        v_flex()
                            .gap_3()
                            .pt_3()
                            .border_t_1()
                            .border_color(theme.border)
                            .children(
                                fields
                                    .iter()
                                    .map(|field| self.bridge_field(card, field, cx)),
                            )
                            .child(
                                h_flex()
                                    .justify_between()
                                    .flex_wrap()
                                    .gap_2()
                                    .pt_1()
                                    .child(
                                        v_flex()
                                            .gap_0p5()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(Label::new(if active {
                                                "配置将在下次连接时生效"
                                            } else {
                                                "连接使用已保存的配置"
                                            }))
                                            .when(
                                                fields.iter().any(|field| {
                                                    matches!(
                                                        field.saved,
                                                        SavedFieldValue::Secret {
                                                            configured: true
                                                        }
                                                    )
                                                }),
                                                |this| {
                                                    this.child(Label::new("密钥留空将保留现有值"))
                                                },
                                            ),
                                    )
                                    .child(
                                        Button::new("save-config")
                                            .outline()
                                            .small()
                                            .label(if card.operation == Some(Operation::Save) {
                                                "正在保存…"
                                            } else {
                                                "保存配置"
                                            })
                                            .disabled(busy)
                                            .on_click(cx.listener(move |view, _, window, cx| {
                                                view.write_bridge_config(id, None, window, cx)
                                            })),
                                    ),
                            )
                    }),
            )
    }

    fn bridge_field(
        &self,
        card: &BrainCard,
        field: &FormField,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = card.descriptor.id;
        let descriptor = field.descriptor;
        let label = if descriptor.required {
            format!("{}（必填）", descriptor.label).into()
        } else {
            SharedString::from(descriptor.label)
        };
        let secret = match field.saved {
            SavedFieldValue::Secret { configured } => Some(configured),
            SavedFieldValue::Public(_) => None,
        };
        let busy = card.operation.is_some();
        h_flex()
            .id(descriptor.id)
            .flex_wrap()
            .gap_2()
            .child(
                v_flex()
                    .w(px(190.))
                    .max_w_full()
                    .flex_shrink_0()
                    .items_start()
                    .gap_0p5()
                    .child(Label::new(label.clone()).text_sm())
                    .children(secret.map(|configured| {
                        pill(
                            if configured {
                                "已托管于钥匙串"
                            } else {
                                "未配置"
                            },
                            cx,
                        )
                    })),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(164.))
                    .gap_2()
                    .child(
                        Input::new(&field.input)
                            .small()
                            .flex_1()
                            .min_w_0()
                            .disabled(busy)
                            .aria_label(label),
                    )
                    .children(secret.map(|configured| {
                        Button::new("clear-secret")
                            .ghost()
                            .small()
                            .flex_shrink_0()
                            .label(if card.operation == Some(Operation::Clear(descriptor.id)) {
                                "正在清除…"
                            } else {
                                "清除密钥"
                            })
                            .accessibility_label(format!("清除{}", descriptor.label))
                            .disabled(!configured || busy)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.write_bridge_config(id, Some(descriptor), window, cx)
                            }))
                    })),
            )
    }

    pub(super) fn bridge_indicator(&self, cx: &App) -> Option<Div> {
        let theme = cx.theme();
        let cards = &self.bridge.cards;
        if cards.is_empty() && self.bridge.error.is_none() {
            return None;
        }
        let (mut connected, mut ready, mut errors) = (0, 0, 0);
        for card in cards {
            match card.status.state {
                BrainConnectionState::Connected => connected += 1,
                BrainConnectionState::LocalReady => ready += 1,
                BrainConnectionState::Error => errors += 1,
                BrainConnectionState::Disconnected => {}
            }
        }
        let (label, color) = match (connected, ready) {
            (0, 0) if self.bridge.error.is_some() => ("桥接不可用".into(), theme.danger),
            (0, 0) if errors > 0 => ("桥接连接异常".into(), theme.danger),
            (0, 0) => ("桥接未连接".into(), theme.muted_foreground),
            (0, ready) => (format!("桥接 · {ready} 个本地就绪"), theme.info),
            (connected, 0) => (format!("桥接 · {connected} 个已连接"), theme.success),
            (connected, ready) => (
                format!("桥接 · {connected} 个已连接，{ready} 个本地就绪"),
                theme.success,
            ),
        };
        Some(
            h_flex()
                .gap_1p5()
                .child(status_dot(color))
                .child(Label::new(label).text_color(theme.muted_foreground)),
        )
    }
}
