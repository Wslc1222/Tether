use std::{
    env,
    path::{Path, PathBuf},
};

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::Input,
        label::Label,
        tooltip::Tooltip,
        ActiveTheme, Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{AccessMode, FollowUpMode, Workspace};

use crate::icons::AppIcon;

use super::{
    details, icon_button, motion::quiet_button, palette::Palette, settings_card, settings_columns,
    status_dot, toast::ToastKind, TetherWindow, View, READING_WIDTH,
};

impl TetherWindow {
    pub(super) fn settings(
        &self,
        plugin_settings: Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let ready = self.runtime.is_some();
        let workspace_count = self.state.workspaces.len();
        let workspace_rows = self.state.workspaces.iter().map(|workspace| {
            let id = workspace.id.clone();
            let name = workspace.name.clone();
            let full_path = SharedString::from(workspace.path.display().to_string());
            let mono_font = cx.theme().mono_font_family.clone();
            h_flex()
                .id(SharedString::from(id.clone()))
                .items_center()
                .justify_between()
                .gap_3()
                .flex_shrink_0()
                .py(px(8.))
                .border_b_1()
                .border_color(palette.hairline)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            Label::new(name.clone())
                                .text_size(px(13.))
                                .line_height(px(16.))
                                .font_medium()
                                .truncate(),
                        )
                        .child(
                            div()
                                .id("workspace-path")
                                .min_w_0()
                                .tooltip({
                                    let mono_font = mono_font.clone();
                                    move |window, cx| {
                                        Tooltip::new(full_path.clone())
                                            .max_w(px(440.))
                                            .font_family(mono_font.clone())
                                            .build(window, cx)
                                    }
                                })
                                .child(
                                    Label::new(display_path(&workspace.path))
                                        .text_size(px(11.))
                                        .line_height(px(14.))
                                        .font_family(mono_font)
                                        .text_color(palette.text_secondary)
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .flex_shrink_0()
                        .child(self.workspace_access(workspace, window, cx))
                        .child(
                            Button::new("remove-workspace")
                                .ghost()
                                .small()
                                .label("移除")
                                .accessibility_label(format!("移除工作区 {name}"))
                                .disabled(!ready)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.confirm_remove_workspace(id.clone(), &name, window, cx);
                                })),
                        ),
                )
        });
        let workspaces = settings_card(palette)
            .flex_1()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(Label::new("工作区").text_size(px(18.)).font_semibold())
                    .when(workspace_count > 0, |el| {
                        el.child(
                            Label::new(format!("{workspace_count} 个"))
                                .text_xs()
                                .text_color(palette.text_secondary),
                        )
                    }),
            )
            .when(workspace_count > 0, |el| {
                el.child(
                    v_flex()
                        .id("settings-workspaces-list")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .children(workspace_rows),
                )
            })
            .when(ready && workspace_count == 0, |el| {
                el.child(
                    Label::new("尚未添加工作区")
                        .text_sm()
                        .text_color(palette.text_secondary),
                )
            })
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Styled::h(Input::new(&self.workspace_path), px(36.))
                            .flex_1()
                            .min_w_0()
                            .bg(palette.canvas_bg)
                            .disabled(!ready)
                            .aria_label("工作区目录路径"),
                    )
                    .child(
                        icon_button(
                            "choose-workspace-directory",
                            AppIcon::FolderOpen,
                            "选择目录…",
                        )
                        .outline()
                        .size(px(36.))
                        .disabled(!ready)
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.choose_workspace_directory(window, cx);
                        })),
                    )
                    .child(
                        Button::new("add-workspace-path")
                            .primary()
                            .h(px(36.))
                            .label("添加")
                            .disabled(
                                !ready || self.workspace_path.read(cx).value().trim().is_empty(),
                            )
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.add_typed_workspace(window, cx)
                            })),
                    ),
            );
        let runners = settings_card(palette)
            .flex_1()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(Label::new("本地执行器").text_size(px(18.)).font_semibold())
                    .child(
                        Button::new("detect-runners")
                            .ghost()
                            .small()
                            .icon(Icon::new(AppIcon::RefreshCw))
                            .label(if self.state.detecting {
                                "正在探测…"
                            } else {
                                "重新探测"
                            })
                            .disabled(!ready || self.state.detecting)
                            .on_click(cx.listener(|view, _, _, cx| view.detect_runners(cx))),
                    ),
            )
            .children(self.state.runners.iter().map(|runner| {
                let (status, color) = if runner.available {
                    ("可用", palette.status_ok)
                } else {
                    ("不可用", palette.text_secondary)
                };
                v_flex()
                    .gap_1p5()
                    .border_t_1()
                    .border_color(palette.hairline)
                    .pt_3()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .gap(px(6.))
                                    .child(self.runner_icon(&runner.id, px(15.), cx))
                                    .child(
                                        Label::new(runner.display_name.clone())
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .font_medium(),
                                    ),
                            )
                            .child(
                                h_flex().gap_1p5().child(status_dot(color)).child(
                                    Label::new(status)
                                        .text_xs()
                                        .text_color(palette.text_secondary),
                                ),
                            ),
                    )
                    .children(runner.binary_path.as_ref().map(|path| {
                        Label::new(display_path(path))
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_secondary)
                    }))
                    .when(runner.available, |el| {
                        el.child(
                            Label::new(format!("{} 个模型", runner.detected_models.len()))
                                .text_xs()
                                .text_color(palette.text_secondary),
                        )
                    })
            }));
        details().child(
            v_flex()
                .w_full()
                .max_w(px(READING_WIDTH))
                .mx_auto()
                .gap_6()
                .child(
                    settings_columns(window, self.plugin_panel_open)
                        .w_full()
                        .child(workspaces)
                        .child(runners),
                )
                .child(self.notification_settings(window, cx))
                .child(self.follow_up_settings(window, cx))
                .child(self.bridge_section(cx))
                .children(plugin_settings),
        )
    }

    fn follow_up_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let segments = [
            (FollowUpMode::Steer, "插话", "follow-up-mode-steer"),
            (FollowUpMode::Queue, "排队", "follow-up-mode-queue"),
        ]
        .map(|(mode, label, selector)| {
            let selected = self.follow_up_mode == mode;
            let button = Button::new(label)
                .small()
                .h(px(22.))
                .rounded(px(11.))
                .label(label)
                .toggled(selected)
                .accessibility_label(format!("运行中发消息默认{label}"))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.follow_up_mode = mode;
                    #[cfg(target_os = "macos")]
                    // NSString 是用户偏好设置支持的属性列表值。
                    unsafe {
                        super::NSUserDefaults::standardUserDefaults().setObject_forKey(
                            Some(&super::NSString::from_str(serialize_follow_up_mode(mode))),
                            &super::NSString::from_str(super::FOLLOW_UP_MODE_KEY),
                        );
                    }
                    cx.notify();
                }));
            quiet_button(
                button,
                selector,
                if selected {
                    (palette.selection(), palette.accent)
                } else {
                    (transparent_black(), palette.text_primary)
                },
                window,
                cx,
            )
            .debug_selector(move || selector.into())
        });
        settings_card(palette).py(px(12.)).child(
            h_flex()
                .items_center()
                .gap_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(Label::new("运行中发消息").text_sm().font_semibold())
                        .child(
                            Label::new("会话执行期间按 Enter 或点击发送的默认行为；支持实时纠正的执行器直接注入当前轮次，其余自动打断并续聊")
                                .text_xs()
                                .text_color(palette.text_secondary),
                        ),
                )
                .child(segmented_control(palette, segments).flex_shrink_0()),
        )
    }

    fn notification_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let segments = [(true, "开启"), (false, "关闭")].map(|(enabled, label)| {
            let selected = enabled == self.notifications.enabled();
            let button = Button::new(label)
                .small()
                .h(px(22.))
                .rounded(px(11.))
                .label(label)
                .toggled(selected)
                .accessibility_label(format!("{label}系统提醒"))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.notifications.set_enabled(enabled);
                    cx.notify();
                }));
            quiet_button(
                button,
                ("notification-mode", enabled as usize),
                if selected {
                    (palette.selection(), palette.accent)
                } else {
                    (transparent_black(), palette.text_primary)
                },
                window,
                cx,
            )
        });
        settings_card(palette).py(px(12.)).child(
            h_flex()
                .items_center()
                .gap_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(Label::new("系统提醒").text_sm().font_semibold())
                        .child(
                            Label::new("本地 CLI 完成、失败或大脑网页回复完成后发送 macOS 通知")
                                .text_xs()
                                .text_color(palette.text_secondary),
                        ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .flex_shrink_0()
                        .child(segmented_control(palette, segments))
                        .child(
                            Button::new("test-system-notification")
                                .ghost()
                                .small()
                                .label("测试提醒")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    let test = view.notifications.test();
                                    cx.spawn(async move |view, cx| {
                                        if let Err(error) = test.await {
                                            let _ = view.update(cx, |view, cx| {
                                                view.toast(ToastKind::Warning, error.message(), cx);
                                            });
                                        }
                                    })
                                    .detach();
                                })),
                        ),
                ),
        )
    }

    fn workspace_access(
        &self,
        workspace: &Workspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = Palette::current(cx);
        let ready = self.runtime.is_some();
        let buttons = [
            (AccessMode::ReadOnly, "只读"),
            (AccessMode::AutoExecute, "自动执行"),
        ]
        .map(|(mode, title)| {
            let selected = workspace.access_mode == mode;
            let id = workspace.id.clone();
            let button = Button::new(title)
                .small()
                .h(px(22.))
                .rounded(px(11.))
                .label(title)
                .toggled(selected)
                .accessibility_label(format!("{} · {title}", workspace.name))
                .disabled(!ready)
                .on_click(cx.listener({
                    let id = id.clone();
                    move |view, _, _, cx| view.set_workspace_mode(&id, mode, cx)
                }));
            quiet_button(
                button,
                SharedString::from(format!("workspace-mode/{id}/{title}")),
                if selected {
                    (palette.selection(), palette.accent)
                } else {
                    (transparent_black(), palette.text_primary)
                },
                window,
                cx,
            )
        });
        segmented_control(palette, buttons)
    }

    pub(super) fn choose_directory_button(
        &self,
        id: &'static str,
        primary: bool,
        cx: &Context<Self>,
    ) -> Button {
        let button = Button::new(id)
            .icon(Icon::new(AppIcon::FolderOpen))
            .label("选择目录…")
            .disabled(self.runtime.is_none())
            .on_click(
                cx.listener(|view, _, window, cx| view.choose_workspace_directory(window, cx)),
            );
        if primary {
            button.primary()
        } else {
            button.outline().small()
        }
    }

    pub(super) fn choose_workspace_directory(&mut self, window: &Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("添加工作区".into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = picker
                .await
                .map_err(|error| error.to_string())
                .and_then(|paths| paths.map_err(|error| error.to_string()));
            let _ = view.update_in(cx, |view, window, cx| match result {
                Ok(Some(paths)) => {
                    if let Some(path) = paths.into_iter().next() {
                        view.add_workspace(path, cx);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    view.focus_workspace_path(window, cx);
                    view.toast(
                        ToastKind::Warning,
                        format!("无法打开目录选择器：{error}"),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub(super) fn focus_workspace_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_view(View::Settings, window, cx);
        self.workspace_path
            .update(cx, |input, cx| input.focus(window, cx));
    }

    pub(super) fn add_typed_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.workspace_path.read(cx).value();
        let text = value.trim();
        if text.is_empty() {
            return;
        }
        let relative = if text == "~" {
            Some("")
        } else {
            text.strip_prefix("~/")
        };
        let path = relative
            .and_then(|relative| {
                env::home_dir().map(|home| home.join(relative.trim_start_matches('/')))
            })
            .unwrap_or_else(|| PathBuf::from(text));
        if self.add_workspace(path, cx) {
            self.workspace_path
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    fn add_workspace(&mut self, path: PathBuf, cx: &mut Context<Self>) -> bool {
        let Some(runtime) = &self.runtime else {
            return false;
        };
        match runtime.add_workspace(path, AccessMode::ReadOnly) {
            Ok(workspace) => {
                self.toast(
                    ToastKind::Success,
                    format!("已添加工作区 {}", workspace.name),
                    cx,
                );
                true
            }
            Err(error) => {
                self.toast(ToastKind::Warning, format!("添加工作区失败：{error}"), cx);
                false
            }
        }
    }

    fn set_workspace_mode(&mut self, id: &str, mode: AccessMode, cx: &mut Context<Self>) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        if let Err(error) = runtime.set_workspace_access_mode(id, mode) {
            self.toast(ToastKind::Warning, format!("切换执行权限失败：{error}"), cx);
        }
    }

    fn confirm_remove_workspace(
        &mut self,
        id: String,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let decision = window.prompt(
            PromptLevel::Warning,
            &format!("移除工作区「{name}」？"),
            Some("此工作区在 Tether 中的会话和记录将被删除。"),
            &[PromptButton::cancel("取消"), PromptButton::new("移除")],
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            if decision.await == Ok(1) {
                let _ = view.update_in(cx, |view, _, cx| {
                    if let Some(runtime) = &view.runtime {
                        match runtime.remove_workspace(&id) {
                            Ok(()) => view.toast(ToastKind::Success, "已移除工作区", cx),
                            Err(error) => view.toast(
                                ToastKind::Warning,
                                format!("移除工作区失败：{error}"),
                                cx,
                            ),
                        }
                    }
                });
            }
        })
        .detach();
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_follow_up_mode(raw: &str) -> FollowUpMode {
    match raw {
        "queue" => FollowUpMode::Queue,
        _ => FollowUpMode::default(),
    }
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn serialize_follow_up_mode(mode: FollowUpMode) -> &'static str {
    match mode {
        FollowUpMode::Steer => "steer",
        FollowUpMode::Queue => "queue",
    }
}

fn segmented_control(palette: Palette, buttons: [Stateful<Div>; 2]) -> Div {
    h_flex()
        .gap_0p5()
        .p(px(1.))
        .rounded_full()
        .border_1()
        .border_color(palette.control_border)
        .bg(palette.canvas_bg)
        .children(buttons)
}

fn display_path(path: &Path) -> String {
    env::home_dir()
        .and_then(|home| path.strip_prefix(home).ok())
        .map_or_else(
            || path.display().to_string(),
            |relative| Path::new("~").join(relative).display().to_string(),
        )
}
