use std::{env, path::PathBuf};

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        input::Input,
        label::Label,
        menu::{PopupMenu, PopupMenuItem},
        popover::Popover,
        Disableable, Icon, Sizable,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{AccessMode, Workspace};

use crate::icons::AppIcon;

use super::{icon_button, palette::Palette, status_dot, toast::ToastKind, TetherWindow, View};

impl TetherWindow {
    pub(super) fn workspace_header(
        &self,
        workspace: &Workspace,
        collapsed: bool,
        activity: Option<(&str, Hsla)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id: SharedString = workspace.id.clone().into();
        let hovered = window.use_keyed_state(
            SharedString::from(format!("workspace-hover:{id}")),
            cx,
            |_, _| false,
        );
        let show_actions = *hovered.read(cx);
        let menu_open = self.open_workspace_menu.as_deref() == Some(id.as_str());
        let palette = Palette::current(cx);
        let (state, chevron) = if collapsed {
            ("已折叠", AppIcon::ChevronRight)
        } else {
            ("已展开", AppIcon::ChevronDown)
        };
        let label = match activity {
            Some((status, _)) => format!("{}，{state}，{status}", workspace.name),
            None => format!("{}，{state}", workspace.name),
        };
        h_flex()
            .id("workspace-header")
            .debug_selector(|| format!("workspace-header:{id}"))
            .w_full()
            .h(px(24.))
            .gap(px(2.))
            .on_hover(move |next, _, cx| {
                hovered.update(cx, |current, cx| {
                    if *current != *next {
                        *current = *next;
                        cx.notify();
                    }
                });
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let id = id.clone();
                    move |_, _, window, cx| {
                        cx.stop_propagation();
                        let (view, id) = (cx.weak_entity(), id.to_string());
                        window.defer(cx, move |_, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.open_workspace_menu = Some(id);
                                cx.notify();
                            });
                        });
                    }
                }),
            )
            .child(
                Button::new("workspace-toggle")
                    .ghost()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(6.))
                    .text_color(palette.text_secondary)
                    .accessibility_label(label)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(6.))
                            .child(Icon::new(chevron).size(px(11.)).flex_shrink_0())
                            .child(
                                Label::new(workspace.name.clone())
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .line_height(px(16.))
                                    .font_semibold(),
                            )
                            .children(activity.map(|(_, color)| {
                                status_dot(color)
                                    .debug_selector(|| format!("workspace-activity:{id}"))
                            })),
                    )
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |view, _, _, cx| {
                            view.toggle_workspace(id.as_str());
                            cx.notify();
                        }
                    })),
            )
            .when(show_actions || menu_open, |header| {
                header
                    .child(
                        icon_button("workspace-new-session", AppIcon::Plus, "在此工作区新建会话")
                            .size(px(22.))
                            .text_color(palette.text_secondary)
                            .debug_selector(|| format!("workspace-new-session:{id}"))
                            .disabled(self.runtime.is_none())
                            .on_click(cx.listener({
                                let id = id.clone();
                                move |view, _, window, cx| {
                                    view.begin_session_in_workspace(Some(id.as_str()), window, cx)
                                }
                            })),
                    )
                    .child(self.workspace_actions(workspace, menu_open, cx))
            })
    }

    fn workspace_actions(
        &self,
        workspace: &Workspace,
        menu_open: bool,
        cx: &mut Context<Self>,
    ) -> Popover {
        let id: SharedString = workspace.id.clone().into();
        let (path, name, default) = (
            workspace.path.clone(),
            workspace.name.clone(),
            workspace.default_runner.clone(),
        );
        let mut runners: Vec<_> = self
            .state
            .runners
            .iter()
            .filter(|runner| runner.available)
            .map(|runner| (Some(runner.id.clone()), runner.display_name.clone(), true))
            .collect();
        if let Some(default) = default.as_ref().filter(|id| {
            !runners
                .iter()
                .any(|(runner, _, _)| runner.as_ref() == Some(id))
        }) {
            runners.push((
                Some(default.clone()),
                format!("{}（不可用）", self.state.runner_display_name(default)),
                false,
            ));
        }
        runners.insert(0, (None, "不指定".into(), true));
        let view = cx.weak_entity();
        let menu_id = id.clone();
        let ready = self.runtime.is_some();
        Popover::new("workspace-popover")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .overlay_closable(false)
            .open(menu_open)
            .trigger(
                icon_button("workspace-actions", AppIcon::Ellipsis, "工作区操作")
                    .size(px(22.))
                    .text_color(Palette::current(cx).text_secondary)
                    .debug_selector(|| format!("workspace-actions:{id}")),
            )
            .on_open_change(cx.listener(move |view, open: &bool, window, cx| {
                if *open {
                    view.open_workspace_menu = Some(menu_id.to_string());
                } else if view.open_workspace_menu.as_deref() == Some(menu_id.as_str()) {
                    view.open_workspace_menu = None;
                    Self::restore_session_menu_focus(window, cx);
                }
                cx.notify();
            }))
            .content(move |_, window, cx| {
                let popover = cx.weak_entity();
                let menu = window.use_keyed_state(SharedString::from(format!("workspace-menu:{id}:{default:?}:{runners:?}")), cx, |window, cx| {
                    let menu = PopupMenu::build(window, cx, |menu, _, _| {
                        let menu = runners.iter().fold(menu.label("默认执行器"), |menu, (runner, label, available)| {
                            let (view, id, runner) = (view.clone(), id.clone(), runner.clone());
                            menu.item(PopupMenuItem::new(label.clone())
                                .checked(runner == default)
                                .disabled(!ready || !available)
                                .on_click(move |_, _, cx| {
                                    let _ = view.update(cx, |view, cx| {
                                        if let Some(runtime) = &view.runtime {
                                            if let Err(error) = runtime.update_workspace_default_runner(id.as_str(), runner.as_deref()) {
                                                view.toast(ToastKind::Warning, format!("设置默认执行器失败：{error}"), cx);
                                            }
                                        }
                                    });
                                }))
                        });
                        menu.separator()
                            .item(PopupMenuItem::new("在 Finder 中打开")
                                .icon(Icon::new(AppIcon::FolderOpen))
                                .disabled(!cfg!(target_os = "macos"))
                                .on_click({
                                    let (view, path) = (view.clone(), path.clone());
                                    move |_, _, cx| {
                                        let _ = view.update(cx, |_, cx| {
                                            Self::open_macos_location(path.clone(), cx);
                                        });
                                    }
                                }))
                            .item(PopupMenuItem::new("移除工作区")
                                .icon(Icon::new(AppIcon::Trash2))
                                .disabled(!ready)
                                .on_click({
                                    let (view, id, name) = (view.clone(), id.to_string(), name.clone());
                                    move |_, window, cx| {
                                        let _ = view.update(cx, |view, cx| {
                                            view.confirm_remove_workspace(id.clone(), &name, window, cx);
                                        });
                                    }
                                }))
                    });
                    window.subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                        let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                    }).detach();
                    menu
                }).read(cx).clone();
                let focus = menu.focus_handle(cx);
                if !focus.contains_focused(window, cx) {
                    focus.focus(window, cx);
                }
                menu
            })
    }

    pub(super) fn workspace_path_input(&self, cx: &Context<Self>) -> Div {
        let palette = Palette::current(cx);
        v_flex()
            .px(px(10.))
            .py_1()
            .gap_1()
            .child(
                Styled::h(Input::new(&self.workspace_path), px(30.))
                    .w_full()
                    .bg(palette.canvas_bg)
                    .aria_label("工作区目录路径"),
            )
            .child(
                h_flex()
                    .self_end()
                    .gap_1()
                    .child(
                        Button::new("cancel-workspace-path")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.show_workspace_path = false;
                                view.focus_composer(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("add-workspace-path")
                            .primary()
                            .small()
                            .label("添加")
                            .disabled(
                                self.runtime.is_none()
                                    || self.workspace_path.read(cx).value().trim().is_empty(),
                            )
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.add_typed_workspace(window, cx)
                            })),
                    ),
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
        if !self.session_list_visible() {
            self.show_view(View::Command, window, cx);
        }
        self.show_workspace_path = true;
        cx.notify();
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
            self.show_workspace_path = false;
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
