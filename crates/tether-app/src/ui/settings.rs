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
        ActiveTheme, Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{AccessMode, Workspace};

use crate::icons::AppIcon;

use super::{
    details, motion::quiet_button, palette::Palette, settings_card, settings_columns, status_dot,
    toast::ToastKind, TetherWindow, View, READING_WIDTH,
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
        let workspace_rows = self
            .state
            .workspaces
            .iter()
            .map(|workspace| {
                let id = workspace.id.clone();
                let name = workspace.name.clone();
                let path = display_path(&workspace.path);
                v_flex()
                    .id(SharedString::from(id.clone()))
                    .gap(px(10.))
                    .pb(px(12.))
                    .border_b_1()
                    .border_color(palette.hairline)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Label::new(path)
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .font_family(cx.theme().mono_font_family.clone()),
                            )
                            .child(
                                Button::new("remove-workspace")
                                    .ghost()
                                    .small()
                                    .label("移除")
                                    .accessibility_label(format!("移除工作区 {name}"))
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
                    )
                    .child(self.workspace_access(workspace, window, cx))
            })
            .collect::<Vec<_>>();
        let workspaces = settings_card(palette)
            .flex_1()
            .child(Label::new("工作区").text_size(px(18.)).font_semibold())
            .children(workspace_rows)
            .when(ready && self.state.workspaces.is_empty(), |el| {
                el.child(
                    Label::new("尚未添加工作区")
                        .text_sm()
                        .text_color(palette.text_secondary),
                )
            })
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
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
                                Button::new("add-workspace-path")
                                    .primary()
                                    .h(px(36.))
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
                    .child(h_flex().justify_end().child(self.choose_directory_button(
                        "choose-workspace-directory",
                        false,
                        cx,
                    ))),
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
                                Label::new(runner.display_name.clone())
                                    .text_sm()
                                    .font_medium(),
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
                .children(plugin_settings),
        )
    }

    pub(super) fn bridge_workspace_card(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        let workspace = self
            .state
            .active()
            .and_then(|row| {
                self.state
                    .workspaces
                    .iter()
                    .find(|workspace| workspace.id == row.session.workspace_id)
            })
            .or_else(|| self.state.workspaces.first());
        settings_card(palette)
            .flex_1()
            .gap_3()
            .pb(px(27.))
            .child(Label::new("设置").text_size(px(18.)).font_semibold())
            .child(
                v_flex()
                    .mt_3()
                    .gap(px(6.))
                    .child(
                        Label::new("工作区")
                            .text_sm()
                            .text_color(palette.text_secondary),
                    )
                    .child(
                        Button::new("workspace-settings")
                            .outline()
                            .h(px(36.))
                            .w_full()
                            .bg(palette.canvas_bg)
                            .tooltip("管理工作区")
                            .accessibility_label("管理工作区")
                            .child(
                                Label::new(workspace.map_or_else(
                                    || "添加工作区".to_owned(),
                                    |workspace| display_path(&workspace.path),
                                ))
                                .text_sm()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .when(workspace.is_some(), |el| {
                                    el.font_family(cx.theme().mono_font_family.clone())
                                }),
                            )
                            .on_click(
                                cx.listener(|view, _, _, cx| view.show_view(View::Settings, cx)),
                            ),
                    ),
            )
            .children(workspace.map(|workspace| self.workspace_access(workspace, window, cx)))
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
                .h(px(30.))
                .flex_1()
                .rounded(px(6.))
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
            .flex_1()
        });
        v_flex()
            .gap(px(6.))
            .child(
                Label::new("执行权限")
                    .text_sm()
                    .text_color(palette.text_secondary),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_0p5()
                    .p_0p5()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(palette.control_border)
                    .bg(palette.canvas_bg)
                    .children(buttons),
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

fn display_path(path: &Path) -> String {
    env::home_dir()
        .and_then(|home| path.strip_prefix(home).ok())
        .map_or_else(
            || path.display().to_string(),
            |relative| Path::new("~").join(relative).display().to_string(),
        )
}
