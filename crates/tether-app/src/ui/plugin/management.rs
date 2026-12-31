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
    details,
    palette::{tabular_numbers, Palette, RADIUS_CARD},
    settings_card, status_dot,
    toast::ToastKind,
    READING_WIDTH,
};

impl PluginOperation {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::SetEnabled(_, true) => "启用",
            Self::SetEnabled(_, false) => "停用",
            Self::Install(_) => "导入插件",
            Self::Uninstall(_) => "卸载",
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
            .when(
                self.panel_open() || self.plugins.right_panel_target(&self.view).is_some(),
                |toolbar| {
                    toolbar.child(OverlayTrigger::wrap(
                        Button::new("preview-plugin-panel")
                            .debug_selector(|| "preview-plugin-panel".into())
                            .ghost()
                            .small()
                            .label(if self.panel_open() {
                                "关闭右侧面板"
                            } else {
                                "预览右侧面板"
                            })
                            .toggled(self.panel_open())
                            .on_click(cx.listener(|view, _, _, cx| {
                                if view.panel_open() {
                                    view.dismiss_visible_panel(cx);
                                } else {
                                    view.plugins.right.panel_plugin = None;
                                    view.set_plugin_panel_open(true, cx);
                                }
                            }))
                            .into_any_element(),
                        &self.plugins.right_panel_triggers,
                    ))
                },
            )
            .child(
                Button::new("open-plugin-dir")
                    .ghost()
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let notice =
            if let Some(error) = self.startup_error.as_ref().or(self.plugins.error.as_ref()) {
                Some((error.clone(), palette.status_error))
            } else if self.plugins.scan == 0 {
                Some(("正在发现插件…".into(), palette.text_secondary))
            } else if self.plugins.cards.is_empty() {
                Some(("尚未发现插件".into(), palette.text_secondary))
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
                        .child(Label::new("插件").text_size(px(20.)).font_semibold())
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
                            .rounded(RADIUS_CARD)
                            .bg(palette.soft_bg.blend(palette.status_warning.opacity(0.055)))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Icon::new(AppIcon::CircleAlert)
                                            .size(px(15.))
                                            .text_color(palette.status_warning),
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
                                        .text_color(palette.text_secondary)
                                },
                            )),
                    )
                })
                .when(!self.plugins.cards.is_empty(), |content| {
                    content.child(
                        settings_card(palette).p_0().gap_0().children(
                            self.plugins
                                .cards
                                .values()
                                .enumerate()
                                .map(|(index, card)| {
                                    self.plugin_card(card, window, cx).when(index > 0, |row| {
                                        row.border_t_1().border_color(palette.hairline)
                                    })
                                }),
                        ),
                    )
                }),
        )
    }

    fn plugin_card(
        &self,
        card: &PluginCard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let snapshot = &card.snapshot;
        let manifest = &snapshot.manifest;
        let id = manifest.id.clone();
        let details = window.use_keyed_state(
            SharedString::from(format!("plugin-details:{id}")),
            cx,
            |_, _| false,
        );
        let expanded = *details.read(cx);
        card.logs_visible.set(expanded && card.logs_open);
        let theme = cx.theme();
        let (status, color, problem) = match &snapshot.state {
            PluginState::Crashed { message } => ("已崩溃", theme.danger, Some(message)),
            _ if card.frontend_only() => {
                if snapshot.enabled {
                    ("主视图网页 · 就绪", theme.success, None)
                } else {
                    ("主视图网页 · 已停用", theme.muted_foreground, None)
                }
            }
            _ if card.declarative_bot_only() => {
                if card.startup_enabled {
                    ("网页 Bot · 已启用", theme.success, None)
                } else {
                    ("网页 Bot · 已停用", theme.muted_foreground, None)
                }
            }
            PluginState::Running => ("运行中", theme.success, None),
            PluginState::Stopped => ("已停止", theme.muted_foreground, None),
        };
        let pending = self.plugins.pending.as_ref();
        let operation = PluginOperation::SetEnabled(id.clone(), !snapshot.enabled);
        let label = operation.label();
        let row = v_flex()
            .id(SharedString::from(id.clone()))
            .p_3()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_2()
                            .child(
                                Icon::new(
                                    manifest
                                        .icon
                                        .as_deref()
                                        .and_then(plugin_icon)
                                        .unwrap_or(AppIcon::Blocks),
                                )
                                .size(px(17.))
                                .text_color(theme.muted_foreground),
                            )
                            .child(
                                Label::new(manifest.name.clone())
                                    .min_w_0()
                                    .truncate()
                                    .font_semibold(),
                            )
                            .child(
                                Label::new(format!("v{}", manifest.version))
                                    .flex_shrink_0()
                                    .text_xs()
                                    .font_features(tabular_numbers())
                                    .text_color(theme.muted_foreground),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .gap_1p5()
                                    .child(status_dot(color))
                                    .child(
                                        Label::new(status)
                                            .text_xs()
                                            .text_color(theme.muted_foreground),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_2()
                            .child(
                                Button::new("plugin-details")
                                    .debug_selector(|| format!("plugin-details:{}", manifest.id))
                                    .ghost()
                                    .small()
                                    .label(if expanded { "收起" } else { "详情" })
                                    .toggled(expanded)
                                    .on_click(move |_, _, cx| {
                                        details.update(cx, |open, cx| {
                                            *open = !*open;
                                            cx.notify();
                                        });
                                    }),
                            )
                            .child(
                                Button::new("plugin-lifecycle")
                                    .debug_selector(|| format!("plugin-enabled:{}", manifest.id))
                                    .ghost()
                                    .small()
                                    .label(label)
                                    .accessibility_label(format!("{label}{}", manifest.name))
                                    .disabled(pending.is_some())
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.manage_plugin(operation.clone(), cx)
                                    })),
                            )
                            .when(snapshot.removable, |row| {
                                let id = id.clone();
                                let title = format!("卸载「{}」？", manifest.name);
                                row.child(
                                    Button::new("plugin-uninstall")
                                        .debug_selector(|| format!("plugin-uninstall:{}", manifest.id))
                                        .ghost()
                                        .small()
                                        .label("卸载")
                                        .disabled(pending.is_some())
                                        .on_click(cx.listener(move |_, _, window, cx| {
                                            let decision = window.prompt(
                                                PromptLevel::Warning,
                                                &title,
                                                Some("将停止插件并删除安装目录和设置，保留独立数据目录。"),
                                                &[PromptButton::cancel("取消"), PromptButton::new("卸载")],
                                                cx,
                                            );
                                            let id = id.clone();
                                            cx.spawn(async move |view, cx| {
                                                if decision.await == Ok(1) {
                                                    let _ = view.update(cx, |view, cx| {
                                                        view.manage_plugin(PluginOperation::Uninstall(id), cx)
                                                    });
                                                }
                                            }).detach();
                                        })),
                                )
                            })
                            .when(
                                !manifest.bots.is_empty()
                                    && snapshot.enabled != card.startup_enabled,
                                |row| {
                                    row.child(
                                        Label::new("重启生效")
                                            .text_xs()
                                            .text_color(theme.muted_foreground),
                                    )
                                },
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
            .when(problem.is_none(), |row| {
                row.children(
                    manifest
                        .description
                        .as_deref()
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        .map(|text| {
                            Label::new(text.to_owned())
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .line_clamp(2)
                        }),
                )
            });
        if !expanded {
            return row;
        }

        let logs_key = SharedString::from(format!("plugin-logs:{id}"));
        let logs_motion = crate::ui::motion::presence(
            logs_key.clone(),
            card.logs_open,
            cx.theme().motion_tokens().duration_normal,
            window,
            cx,
        );
        let chevron = crate::ui::motion::chevron(
            SharedString::from(format!("plugin-logs-chevron:{id}")),
            card.logs_open,
            window,
            cx,
        );
        let theme = cx.theme();
        let slots = manifest
            .slots
            .iter()
            .map(|slot| match slot {
                PluginSlot::LeftSidebar => "左侧栏",
                PluginSlot::MainView => "主视图",
                PluginSlot::CommandTab => "指挥台标签页",
                PluginSlot::MainHeader => "主顶栏",
                PluginSlot::HeaderTools => "顶栏工具",
                PluginSlot::Popover => "浮卡",
                PluginSlot::RightPanel => "右侧面板",
                PluginSlot::SettingsSection => "设置",
                PluginSlot::Modal => "弹窗",
            })
            .collect::<Vec<_>>();
        let mut capabilities = Vec::new();
        if !manifest.runners.is_empty() {
            capabilities.push(format!("执行器 {}", manifest.runners.len()));
        }
        if !manifest.bots.is_empty() {
            capabilities.push(format!("Bot {}", manifest.bots.len()));
        }
        if manifest.mcp.is_some() {
            capabilities.push("MCP 已声明".into());
        }
        row.when(!slots.is_empty(), |row| {
            row.child(
                Label::new(format!("槽位 · {}", slots.join("、")))
                    .text_xs()
                    .text_color(theme.muted_foreground),
            )
        })
        .when(!capabilities.is_empty(), |row| {
            row.child(
                Label::new(capabilities.join(" · "))
                    .text_xs()
                    .font_features(tabular_numbers())
                    .text_color(theme.muted_foreground),
            )
        })
        .child(
            v_flex()
                .items_start()
                .gap_2()
                .child(
                    Button::new("plugin-logs-toggle")
                        .ghost()
                        .small()
                        .accessibility_label("最近日志")
                        .child(chevron.size(px(13.)))
                        .child(Label::new("最近日志").text_sm())
                        .toggled(card.logs_open)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(card) = view.plugins.cards.get_mut(&id) {
                                card.logs_open = !card.logs_open;
                                cx.notify();
                            }
                        })),
                )
                .when(logs_motion.should_render(), |logs| {
                    logs.child(crate::ui::motion::reveal(
                        logs_key,
                        logs_motion.progress,
                        render_logs(
                            "plugin-logs",
                            snapshot
                                .logs
                                .iter()
                                .rev()
                                .map(|entry| format!("[{}] {}", entry.level, entry.message).into()),
                            cx,
                        ),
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
        let has_bots = match &operation {
            PluginOperation::SetEnabled(id, _) | PluginOperation::Uninstall(id) => self
                .plugins
                .cards
                .get(id)
                .is_some_and(|c| !c.snapshot.manifest.bots.is_empty()),
            PluginOperation::Install(_) => false,
        };
        self.plugins.pending = Some(operation.clone());
        cx.spawn(async move |view, cx| {
            let result = result.await;
            let _ = view.update(cx, |view, cx| {
                view.plugins.pending = None;
                match result {
                    Ok(Ok(())) => {
                        let label = match operation {
                            PluginOperation::SetEnabled(..) if has_bots => {
                                "已更新启用状态，Bot 变更将在重启 Tether 后生效"
                            }
                            PluginOperation::SetEnabled(_, true) => "插件已启用",
                            PluginOperation::SetEnabled(_, false) => "插件已停用",
                            PluginOperation::Install(_) => "插件已安装，可在此启用",
                            PluginOperation::Uninstall(_) if has_bots => {
                                "插件已卸载，Bot 变更将在重启 Tether 后生效"
                            }
                            PluginOperation::Uninstall(_) => "插件已卸载",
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
