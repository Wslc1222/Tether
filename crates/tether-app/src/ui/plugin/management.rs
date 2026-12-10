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
use tether_plugins::{PluginDiscoveryIssue, PluginSlot, PluginState};

use crate::{icons::AppIcon, plugin_worker::PluginOperation};

use super::{plugin_icon, render_logs, OverlayTrigger, PluginCard, TetherWindow};
use crate::ui::{
    details, palette::Palette, pill, settings_card, status_dot, toast::ToastKind, READING_WIDTH,
};

impl PluginOperation {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::SetEnabled(_, true) => "启用",
            Self::SetEnabled(_, false) => "停用",
            Self::Install(_) => "导入插件",
        }
    }
}

impl TetherWindow {
    fn plugin_toolbar(&self, cx: &Context<Self>) -> Div {
        let pending = self.plugins.pending.as_ref();
        let root = self.plugins.install_root.clone();
        h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                Button::new("import-plugin")
                    .debug_selector(|| "import-plugin".into())
                    .outline()
                    .small()
                    .icon(Icon::new(AppIcon::Plus))
                    .label(if matches!(pending, Some(PluginOperation::Install(_))) {
                        "正在导入…"
                    } else {
                        "导入插件（ZIP）"
                    })
                    .tooltip("从 ZIP 文件安装插件")
                    .disabled(self.plugins.scan == 0 || pending.is_some())
                    .on_click(cx.listener(|view, _, _, cx| view.choose_plugin_archive(cx))),
            )
            .child(OverlayTrigger::wrap(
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
                        view.plugins.panel_plugin = None;
                        view.set_plugin_panel_open(!view.plugin_panel_open, cx);
                    }))
                    .into_any_element(),
                &self.plugins.right_panel_triggers,
            ))
            .child(
                Button::new("open-plugin-dir")
                    .outline()
                    .small()
                    .label("打开插件目录")
                    .disabled(root.is_none())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let Some(path) = root.clone() else { return };
                        let create = cx.background_spawn(async move {
                            std::fs::create_dir_all(&path).map(|()| path)
                        });
                        cx.spawn(async move |view, cx| {
                            let result = create.await;
                            let _ = view.update(cx, |view, cx| match result {
                                Ok(path) => cx.open_with_system(&path),
                                Err(error) => view.toast(
                                    ToastKind::Warning,
                                    format!("打开插件目录失败：{error}"),
                                    cx,
                                ),
                            });
                        })
                        .detach();
                    })),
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
            _ if card.frontend_only() => {
                if snapshot.enabled {
                    ("主视图网页 · 就绪", theme.success, None)
                } else {
                    ("主视图网页 · 已停用", theme.muted_foreground, None)
                }
            }
            PluginState::Running => ("运行中", theme.success, None),
            PluginState::Stopped => ("已停止", theme.muted_foreground, None),
            PluginState::Crashed { message } => ("已崩溃", theme.danger, Some(message)),
        };
        let pending = self.plugins.pending.as_ref();
        let operation = PluginOperation::SetEnabled(id.clone(), !snapshot.enabled);
        let label = operation.label();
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
                                    .children(manifest.icon.as_deref().and_then(plugin_icon).map(
                                        |icon| {
                                            Icon::new(icon)
                                                .size(px(17.))
                                                .text_color(Palette::current(cx).text_secondary)
                                        },
                                    ))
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
                                    .debug_selector(|| format!("plugin-enabled:{}", manifest.id))
                                    .outline()
                                    .small()
                                    .label(label)
                                    .accessibility_label(format!("{label}{}", manifest.name))
                                    .disabled(pending.is_some())
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.manage_plugin(operation.clone(), cx)
                                    })),
                            )
                            .when(
                                (!card.frontend_only() || !manifest.brains.is_empty())
                                    && snapshot.enabled != card.startup_enabled,
                                |row| row.child(pill("重启生效", cx)),
                            ),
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
                            PluginSlot::LeftSidebar => "左侧栏",
                            PluginSlot::MainView => "主视图",
                            PluginSlot::MainHeader => "主顶栏",
                            PluginSlot::Popover => "浮卡",
                            PluginSlot::RightPanel => "右侧面板",
                            PluginSlot::SettingsSection => "设置",
                            PluginSlot::Modal => "弹窗",
                        };
                        pill(label, cx).id(("slot", index))
                    })),
            )
            .child(
                Label::new(format!(
                    "执行器 {} · 大脑 {} · MCP {}",
                    manifest.runners.len(),
                    manifest.brains.len(),
                    if manifest.mcp.is_some() {
                        "已声明"
                    } else {
                        "无"
                    }
                ))
                .text_xs()
                .text_color(theme.muted_foreground),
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

    fn choose_plugin_archive(&mut self, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("导入插件 ZIP 文件".into()),
        });
        cx.spawn(async move |view, cx| {
            let result = picker
                .await
                .map_err(|error| error.to_string())
                .and_then(|paths| paths.map_err(|error| error.to_string()));
            let _ = view.update(cx, |view, cx| match result {
                Ok(Some(paths)) => {
                    if let Some(path) = paths.into_iter().next() {
                        view.manage_plugin(PluginOperation::Install(path), cx);
                    }
                }
                Ok(None) => {}
                Err(error) => view.toast(
                    ToastKind::Warning,
                    format!("无法打开插件文件选择器：{error}"),
                    cx,
                ),
            });
        })
        .detach();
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
                            PluginOperation::SetEnabled(..) => "已更新启用状态，重启 Tether 后生效",
                            PluginOperation::Install(_) => "插件已安装，可启用后重启 Tether",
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
