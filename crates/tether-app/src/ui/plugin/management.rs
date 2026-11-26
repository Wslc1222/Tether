use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        tooltip::Tooltip,
        ActiveTheme, Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_plugins::{PluginDiscoveryIssue, PluginPermission, PluginSlot, PluginState};

use crate::{icons::AppIcon, plugin_worker::PluginOperation};

use super::{render_logs, PluginCard, TetherWindow};
use crate::ui::{
    details, palette::Palette, pill, settings_card, status_dot, toast::ToastKind, READING_WIDTH,
};

impl PluginOperation {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Start(_) => "启动",
            Self::Stop(_) => "停止",
            Self::Reload(_) => "热重载",
            Self::ReloadAll => "全部热重载",
            Self::Rediscover => "重新发现",
        }
    }
}

impl TetherWindow {
    fn plugin_toolbar(&self, cx: &Context<Self>) -> Div {
        let pending = self.plugins.pending.as_ref();
        let reload = PluginOperation::ReloadAll;
        let scan = PluginOperation::Rediscover;
        h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                Button::new("preview-plugin-panel")
                    .outline()
                    .small()
                    .label(if self.plugin_panel_open {
                        "关闭右侧面板"
                    } else {
                        "预览右侧面板"
                    })
                    .toggled(self.plugin_panel_open)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.set_plugin_panel_open(!view.plugin_panel_open, cx);
                    })),
            )
            .child(
                Button::new("reload-all-plugins")
                    .outline()
                    .small()
                    .icon(Icon::new(AppIcon::RotateCw))
                    .label(if pending == Some(&reload) {
                        "正在热重载…"
                    } else {
                        reload.label()
                    })
                    .disabled(self.plugins.cards.is_empty() || pending.is_some())
                    .on_click(
                        cx.listener(move |view, _, _, cx| view.manage_plugin(reload.clone(), cx)),
                    ),
            )
            .child(
                Button::new("rediscover-plugins")
                    .outline()
                    .small()
                    .icon(Icon::new(AppIcon::ScanSearch))
                    .label(if pending == Some(&scan) {
                        "正在发现…"
                    } else {
                        scan.label()
                    })
                    .disabled(
                        self.plugins.worker.is_none()
                            || pending.is_some()
                            || (self.plugins.scan == 0 && self.plugins.error.is_none()),
                    )
                    .on_click(
                        cx.listener(move |view, _, _, cx| view.manage_plugin(scan.clone(), cx)),
                    ),
            )
    }

    pub(in crate::ui) fn plugin_management(
        &self,
        status: Option<Stateful<Div>>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let theme = cx.theme();
        let notice =
            if let Some(error) = self.startup_error.as_ref().or(self.plugins.error.as_ref()) {
                Some((error.clone(), theme.danger))
            } else if self.plugins.scan == 0 {
                Some(("正在发现插件…".into(), theme.muted_foreground))
            } else if self.plugins.cards.is_empty() {
                Some(("尚未发现插件".into(), theme.muted_foreground))
            } else {
                None
            };
        details().child(
            v_flex()
                .w_full()
                .max_w(px(READING_WIDTH))
                .mx_auto()
                .gap_4()
                .child(
                    h_flex()
                        .justify_between()
                        .flex_wrap()
                        .gap_3()
                        .child(Label::new("插件").text_size(px(18.)).font_semibold())
                        .child(self.plugin_toolbar(cx)),
                )
                .children(status.map(|status| settings_card(palette).p_3().child(status)))
                .children(
                    notice.map(|(message, color)| Label::new(message).text_sm().text_color(color)),
                )
                .when(!self.plugins.issues.is_empty(), |content| {
                    content.child(
                        v_flex()
                            .gap_2()
                            .p_3()
                            .rounded_md()
                            .bg(theme.warning.opacity(0.08))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Icon::new(AppIcon::CircleAlert)
                                            .size(px(15.))
                                            .text_color(theme.warning),
                                    )
                                    .child(Label::new("插件发现异常").text_sm().font_medium()),
                            )
                            .children(self.plugins.issues.iter().enumerate().map(
                                |(index, issue)| {
                                    let message = match issue {
                                        PluginDiscoveryIssue::Unavailable { path, message } => {
                                            format!("{}：{message}", path.display())
                                        }
                                        PluginDiscoveryIssue::Duplicate { id, kept, ignored } => {
                                            format!(
                                                "插件 {id} 重复，采用 {}，跳过 {}。",
                                                kept.display(),
                                                ignored.display()
                                            )
                                        }
                                    };
                                    Label::new(message)
                                        .id(index)
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                },
                            )),
                    )
                })
                .children(
                    self.plugins
                        .cards
                        .values()
                        .map(|card| self.plugin_card(card, cx)),
                ),
        )
    }

    fn plugin_card(&self, card: &PluginCard, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let snapshot = &card.snapshot;
        let manifest = &snapshot.manifest;
        let id = manifest.id.clone();
        let (status, color, problem) = match &snapshot.state {
            PluginState::Running => ("运行中", theme.success, None),
            PluginState::Stopped => ("已停止", theme.muted_foreground, None),
            PluginState::Crashed { message } => ("已崩溃", theme.danger, Some(message)),
        };
        let pending = self.plugins.pending.as_ref();
        let running = snapshot.state == PluginState::Running;
        let operation = if running {
            PluginOperation::Stop(id.clone())
        } else {
            PluginOperation::Start(id.clone())
        };
        let label = match pending {
            Some(PluginOperation::Start(target)) if target == &id => "正在启动…",
            Some(PluginOperation::Stop(target)) if target == &id => "正在停止…",
            _ => operation.label(),
        };
        let chevron = if card.logs_open {
            AppIcon::ChevronDown
        } else {
            AppIcon::ChevronRight
        };
        settings_card(Palette::current(cx))
            .id(SharedString::from(id.clone()))
            .gap_3()
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_between()
                    .gap_3()
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap_1()
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        Label::new(manifest.name.clone()).min_w_0().font_semibold(),
                                    )
                                    .child(
                                        h_flex().gap_1p5().child(status_dot(color)).child(
                                            Label::new(status)
                                                .text_xs()
                                                .text_color(theme.muted_foreground),
                                        ),
                                    ),
                            )
                            .child(
                                Label::new(format!("v{}", manifest.version))
                                    .text_xs()
                                    .text_color(theme.muted_foreground),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("plugin-lifecycle")
                                    .outline()
                                    .small()
                                    .label(label)
                                    .accessibility_label(format!("{label}{}", manifest.name))
                                    .disabled(pending.is_some())
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.manage_plugin(operation.clone(), cx)
                                    })),
                            )
                            .child(reload_button(&id, false, pending, cx)),
                    ),
            )
            .children(problem.map(|message| {
                let message = SharedString::from(message.clone());
                div()
                    .id("plugin-error")
                    .min_w_0()
                    .child(
                        Label::new(message.clone())
                            .text_sm()
                            .text_color(theme.danger)
                            .line_clamp(3),
                    )
                    .tooltip(move |window, cx| {
                        Tooltip::new(message.clone())
                            .max_w(px(440.))
                            .build(window, cx)
                    })
            }))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .child(
                        Label::new("槽位")
                            .text_xs()
                            .text_color(theme.muted_foreground),
                    )
                    .children(manifest.slots.iter().enumerate().map(|(index, slot)| {
                        let label = match slot {
                            PluginSlot::Popover => "浮卡",
                            PluginSlot::RightPanel => "右侧面板",
                            PluginSlot::SettingsSection => "设置",
                        };
                        pill(label, cx).id(("slot", index))
                    })),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .child(
                        Label::new("权限")
                            .text_xs()
                            .text_color(theme.muted_foreground),
                    )
                    .when(manifest.permissions.is_empty(), |row| {
                        row.child(pill("无", cx))
                    })
                    .children(manifest.permissions.iter().enumerate().map(
                        |(index, permission)| {
                            let label = match permission {
                                PluginPermission::ReadSessions => "读取会话",
                                PluginPermission::ReadSessionContent => "读取会话内容",
                                PluginPermission::ReadRunners => "读取执行器",
                                PluginPermission::ReadAccounts => "读取账号额度",
                                PluginPermission::ReadWorkspaces => "读取工作区",
                                PluginPermission::DriveSessions => "发起会话",
                                PluginPermission::UiEffects => "界面操作",
                            };
                            pill(label.to_owned(), cx).id(("permission", index))
                        },
                    )),
            )
            .child(
                v_flex()
                    .items_start()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(
                        Button::new("plugin-logs-toggle")
                            .ghost()
                            .small()
                            .icon(Icon::new(chevron))
                            .label("最近日志")
                            .toggled(card.logs_open)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if let Some(card) = view.plugins.cards.get_mut(&id) {
                                    card.logs_open = !card.logs_open;
                                    cx.notify();
                                }
                            })),
                    )
                    .when(card.logs_open, |logs| {
                        logs.child(render_logs(
                            "plugin-logs",
                            snapshot
                                .logs
                                .iter()
                                .rev()
                                .map(|entry| format!("[{}] {}", entry.level, entry.message).into()),
                            cx,
                        ))
                    }),
            )
    }

    fn manage_plugin(&mut self, operation: PluginOperation, cx: &mut Context<Self>) {
        if self.plugins.pending.is_some() {
            return;
        }
        let Some(result) = self
            .plugins
            .worker
            .as_ref()
            .and_then(|worker| worker.manage(operation.clone()))
        else {
            self.toast(ToastKind::Warning, "插件后台不可用", cx);
            return;
        };
        self.plugins.pending = Some(operation.clone());
        cx.spawn(async move |view, cx| {
            let result = result.await;
            let _ = view.update(cx, |view, cx| {
                view.plugins.pending = None;
                match result {
                    Ok(Ok(())) => {
                        let label = match operation {
                            PluginOperation::Start(_) => "已启动插件",
                            PluginOperation::Stop(_) => "已停止插件",
                            PluginOperation::Reload(_) => "已热重载插件",
                            PluginOperation::ReloadAll => "已热重载全部插件",
                            PluginOperation::Rediscover => "已重新发现插件",
                        };
                        view.toast(ToastKind::Success, label, cx);
                    }
                    Ok(Err(error)) => view.toast(
                        ToastKind::Warning,
                        format!("{}失败：{error}", operation.label()),
                        cx,
                    ),
                    Err(_) => view.toast(ToastKind::Warning, "插件后台已停止", cx),
                }
            });
        })
        .detach();
        cx.notify();
    }
}

pub(super) fn reload_button(
    id: &str,
    icon_only: bool,
    pending: Option<&PluginOperation>,
    cx: &Context<TetherWindow>,
) -> Button {
    let operation = PluginOperation::Reload(id.to_owned());
    let label = if pending == Some(&operation) {
        "正在热重载…"
    } else {
        operation.label()
    };
    Button::new("reload-plugin")
        .small()
        .icon(Icon::new(AppIcon::RotateCw))
        .when(icon_only, |button| button.ghost().xsmall().tooltip(label))
        .when(!icon_only, |button| button.outline().label(label))
        .accessibility_label(label)
        .disabled(pending.is_some())
        .on_click(cx.listener(move |view, _, _, cx| view.manage_plugin(operation.clone(), cx)))
}
