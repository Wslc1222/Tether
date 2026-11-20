use std::{env, path::PathBuf};

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::Input,
        label::Label,
        ActiveTheme, Disableable, Icon, Selectable, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::AccessMode;

use crate::icons::AppIcon;

use super::{details, details_row, status_dot, TetherWindow, View};

impl TetherWindow {
    pub(super) fn settings(&self, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let ready = self.runtime.is_some();
        details()
            .gap_6()
            .child(
                v_flex()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(Label::new("本地执行器").font_semibold())
                            .child(
                                Button::new("detect-runners")
                                    .outline()
                                    .small()
                                    .icon(Icon::new(AppIcon::RefreshCw))
                                    .label(if self.state.detecting {
                                        "正在探测…"
                                    } else {
                                        "重新探测"
                                    })
                                    .disabled(!ready || self.state.detecting)
                                    .on_click(
                                        cx.listener(|view, _, _, cx| view.detect_runners(cx)),
                                    ),
                            ),
                    )
                    .children(self.state.runners.iter().map(|runner| {
                        let (status, color) = if runner.available {
                            ("可用", theme.success)
                        } else {
                            ("不可用", theme.muted_foreground)
                        };
                        details_row(
                            SharedString::from(runner.id.clone()),
                            runner.display_name.clone(),
                            Some(runner.binary_path.as_ref().map_or_else(
                                || "未检测到可执行文件".into(),
                                |path| path.display().to_string(),
                            )),
                            h_flex()
                                .gap_3()
                                .child(
                                    Label::new(format!("{} 个模型", runner.detected_models.len()))
                                        .text_color(theme.muted_foreground),
                                )
                                .child(
                                    h_flex()
                                        .gap_1p5()
                                        .child(status_dot(color))
                                        .child(Label::new(status)),
                                ),
                            cx,
                        )
                    })),
            )
            .child(
                v_flex()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(Label::new("工作区白名单").font_semibold())
                            .child(self.choose_directory_button(
                                "choose-workspace-directory",
                                false,
                                cx,
                            )),
                    )
                    .child(
                        h_flex()
                            .pt_3()
                            .pb_2()
                            .gap_2()
                            .child(
                                Input::new(&self.workspace_path)
                                    .flex_1()
                                    .min_w_0()
                                    .disabled(!ready)
                                    .aria_label("工作区目录路径"),
                            )
                            .child(
                                Button::new("add-workspace-path")
                                    .outline()
                                    .label("添加")
                                    .disabled(
                                        !ready
                                            || self
                                                .workspace_path
                                                .read(cx)
                                                .value()
                                                .trim()
                                                .is_empty(),
                                    )
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.add_typed_workspace(window, cx)
                                    })),
                            ),
                    )
                    .when(ready && self.state.workspaces.is_empty(), |this| {
                        this.child(
                            Label::new("尚未添加工作区")
                                .py_2()
                                .text_sm()
                                .text_color(theme.muted_foreground),
                        )
                    })
                    .children(self.state.workspaces.iter().map(|workspace| {
                        let id = workspace.id.clone();
                        let name = workspace.name.clone();
                        details_row(
                            SharedString::from(id.clone()),
                            name.clone(),
                            Some(workspace.path.display().to_string()),
                            h_flex()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .gap_0p5()
                                        .p_0p5()
                                        .rounded_md()
                                        .bg(theme.muted)
                                        .children(
                                            [
                                                (AccessMode::ReadOnly, "只读"),
                                                (AccessMode::AutoExecute, "自动执行"),
                                            ]
                                            .map(
                                                |(mode, title)| {
                                                    let id = id.clone();
                                                    Button::new(title)
                                                        .ghost()
                                                        .small()
                                                        .label(title)
                                                        .accessibility_label(format!(
                                                            "{} · {title}",
                                                            workspace.name
                                                        ))
                                                        .selected(workspace.access_mode == mode)
                                                        .disabled(!ready)
                                                        .on_click(cx.listener(
                                                            move |view, _, _, cx| {
                                                                view.set_workspace_mode(
                                                                    &id, mode, cx,
                                                                );
                                                            },
                                                        ))
                                                },
                                            ),
                                        ),
                                )
                                .child(
                                    Button::new("remove-workspace")
                                        .ghost()
                                        .small()
                                        .label("移除")
                                        .accessibility_label(format!(
                                            "移除工作区 {}",
                                            workspace.name
                                        ))
                                        .disabled(!ready)
                                        .on_click(cx.listener(move |view, _, window, cx| {
                                            view.confirm_remove_workspace(
                                                id.clone(),
                                                &name,
                                                window,
                                                cx,
                                            );
                                        })),
                                ),
                            cx,
                        )
                    })),
            )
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

    fn choose_workspace_directory(&mut self, window: &Window, cx: &mut Context<Self>) {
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
                    view.feedback = Some(format!("无法打开目录选择器：{error}").into());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn focus_workspace_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_view(View::Settings, cx);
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
                self.feedback = Some(format!("已添加工作区 {}", workspace.name).into());
                cx.notify();
                true
            }
            Err(error) => {
                self.feedback = Some(format!("添加工作区失败：{error}").into());
                cx.notify();
                false
            }
        }
    }

    fn set_workspace_mode(&mut self, id: &str, mode: AccessMode, cx: &mut Context<Self>) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        self.feedback = match runtime.set_workspace_access_mode(id, mode) {
            Ok(()) => None,
            Err(error) => Some(format!("切换执行模式失败：{error}").into()),
        };
        cx.notify();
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
                        view.feedback = Some(match runtime.remove_workspace(&id) {
                            Ok(()) => "已移除工作区".into(),
                            Err(error) => format!("移除工作区失败：{error}").into(),
                        });
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }
}
