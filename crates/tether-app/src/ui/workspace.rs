use std::{env, path::PathBuf, rc::Rc};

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
use tether_core::{AccessMode, Workspace, WorkspaceGroup};

use crate::icons::AppIcon;

use super::{
    icon_button,
    palette::{Palette, RADIUS_CARD, RADIUS_CONTROL},
    status_dot,
    toast::ToastKind,
    TetherWindow, View,
};

pub(super) enum WorkspaceGroupEdit {
    Create,
    Rename(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SidebarDragKind {
    Workspace,
    WorkspaceGroup,
}

fn start_sidebar_drag_preview(
    view: WeakEntity<TetherWindow>,
    kind: SidebarDragKind,
    name: String,
    icon: AppIcon,
    cx: &mut App,
) -> Entity<WorkspaceDragPreview> {
    let _ = view.update(cx, |view, cx| {
        view.active_sidebar_drag = Some(kind);
        cx.notify();
    });
    cx.new(|cx| {
        cx.on_release(move |_, cx| {
            let _ = view.update(cx, |view, cx| {
                if view.active_sidebar_drag == Some(kind) {
                    view.active_sidebar_drag = None;
                    cx.notify();
                }
            });
        })
        .detach();
        WorkspaceDragPreview { name, icon }
    })
}

struct WorkspaceDrag {
    id: String,
    name: String,
}

struct WorkspaceGroupDrag {
    id: String,
    name: String,
}

struct WorkspaceDragPreview {
    name: String,
    icon: AppIcon,
}

impl Render for WorkspaceDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        h_flex()
            .debug_selector(|| "workspace-drag-preview".into())
            .max_w(px(super::SIDEBAR_WIDTH - 24.))
            .gap_2()
            .px_2()
            .py_1()
            .rounded(RADIUS_CARD)
            .bg(palette.surface_bg)
            .shadow_md()
            .text_color(palette.text_primary)
            .child(Icon::new(self.icon).size(px(14.)).flex_shrink_0())
            .child(Label::new(self.name.clone()).text_size(px(13.)).truncate())
    }
}

fn sidebar_drop_edges<T: 'static>(
    accent: Hsla,
    accepts: impl Fn(&T) -> bool + Clone + 'static,
    on_drop: impl Fn(&T, bool, &mut App) + 'static,
) -> [Stateful<Div>; 2] {
    let on_drop = Rc::new(on_drop);
    [true, false].map(|before| {
        let accepts = accepts.clone();
        let on_drop = on_drop.clone();
        div()
            .id(if before { "drop-before" } else { "drop-after" })
            .absolute()
            .left_0()
            .right_0()
            .h(relative(0.5))
            .when(before, |edge| edge.top_0().border_t_1())
            .when(!before, |edge| edge.bottom_0().border_b_1())
            .border_color(transparent_black())
            .drag_over::<T>(move |style, drag, _, _| {
                if accepts(drag) {
                    style.border_color(accent).bg(accent.opacity(0.08))
                } else {
                    style
                }
            })
            .on_drop(move |drag, _, cx| on_drop(drag, before, cx))
    })
}

impl TetherWindow {
    pub(super) fn is_sidebar_dragging(&self, kind: SidebarDragKind, cx: &App) -> bool {
        cx.has_active_drag() && self.active_sidebar_drag == Some(kind)
    }

    pub(super) fn workspace_group_header(
        &self,
        group: &WorkspaceGroup,
        collapsed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let palette = Palette::current(cx);
        let id = group.id.clone();
        let name = group.name.clone();
        let state = if collapsed { "已折叠" } else { "已展开" };
        let chevron = super::motion::chevron(
            SharedString::from(format!("workspace-chevron:{id}")),
            !collapsed,
            window,
            cx,
        );
        let row_id = SharedString::from(format!("workspace-group-header:{id}"));
        let hovered = window.use_keyed_state(
            SharedString::from(format!("workspace-group-hover:{id}")),
            cx,
            |_, _| false,
        );
        let menu_open = self.open_workspace_group_menu.as_deref() == Some(id.as_str());
        let show_menu = *hovered.read(cx) || menu_open;
        let draggable = self.runtime.is_some();
        let group_drop = self.is_sidebar_dragging(SidebarDragKind::WorkspaceGroup, cx);
        let drag_view = cx.weak_entity();
        h_flex()
            .id(row_id.clone())
            .debug_selector(|| row_id.to_string())
            .relative()
            .w_full()
            .h(px(28.))
            .rounded(RADIUS_CONTROL)
            .border_1()
            .border_color(transparent_black())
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
                        let (view, id) = (cx.weak_entity(), id.clone());
                        window.defer(cx, move |_, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.open_workspace_group_menu = Some(id);
                                cx.notify();
                            });
                        });
                    }
                }),
            )
            .when(draggable, |row| {
                row.on_drag(
                    WorkspaceGroupDrag {
                        id: id.clone(),
                        name: name.clone(),
                    },
                    move |drag, _, _, cx| {
                        start_sidebar_drag_preview(
                            drag_view.clone(),
                            SidebarDragKind::WorkspaceGroup,
                            drag.name.clone(),
                            AppIcon::Folders,
                            cx,
                        )
                    },
                )
            })
            .drag_over::<WorkspaceDrag>(|style, _, _, cx| {
                let palette = Palette::current(cx);
                style.border_color(palette.accent).bg(palette.selection())
            })
            .on_drop(cx.listener({
                let id = id.clone();
                move |view, drag: &WorkspaceDrag, _, cx| {
                    view.move_sidebar_workspace(&drag.id, Some(&id), None, cx);
                }
            }))
            .child(
                Button::new("workspace-group-toggle")
                    .ghost()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(5.))
                    .accessibility_label(format!("{name}，{state}"))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(6.))
                            .child(chevron.size(px(11.)).flex_shrink_0())
                            .child(
                                Label::new(name)
                                    .text_size(px(11.5))
                                    .text_color(palette.text_secondary)
                                    .font_medium()
                                    .truncate(),
                            ),
                    )
                    .on_click(cx.listener({
                        let id = id.clone();
                        move |view, _, _, cx| {
                            view.toggle_workspace_group(&id);
                            cx.notify();
                        }
                    })),
            )
            .when(show_menu, |row| {
                row.child(self.workspace_group_actions(group, menu_open, cx))
            })
            .when(group_drop, |row| {
                row.children(sidebar_drop_edges(
                    palette.accent,
                    {
                        let id = id.clone();
                        move |drag: &WorkspaceGroupDrag| drag.id != id
                    },
                    {
                        let view = cx.weak_entity();
                        move |drag, before, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.reorder_sidebar_workspace_group(&drag.id, &id, before, cx);
                            });
                        }
                    },
                ))
            })
    }

    fn workspace_group_actions(
        &self,
        group: &WorkspaceGroup,
        menu_open: bool,
        cx: &mut Context<Self>,
    ) -> Popover {
        let id: SharedString = group.id.clone().into();
        let delete_title = format!("删除分组「{}」？", group.name);
        let menu_id = id.clone();
        let view = cx.weak_entity();
        let ready = self.runtime.is_some();
        Popover::new("workspace-group-popover")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .overlay_closable(false)
            .open(menu_open)
            .trigger(
                icon_button("workspace-group-actions", AppIcon::Ellipsis, "分组操作")
                    .size(px(22.))
                    .text_color(Palette::current(cx).text_secondary)
                    .debug_selector(|| format!("workspace-group-actions:{id}")),
            )
            .on_open_change(cx.listener(move |view, open: &bool, window, cx| {
                if *open {
                    view.open_workspace_group_menu = Some(menu_id.to_string());
                } else if view.open_workspace_group_menu.as_deref() == Some(menu_id.as_str()) {
                    view.open_workspace_group_menu = None;
                    Self::restore_session_menu_focus(window, cx);
                }
                cx.notify();
            }))
            .content(move |_, window, cx| {
                let popover = cx.weak_entity();
                let menu = window
                    .use_keyed_state(
                        SharedString::from(format!("workspace-group-menu:{id}:{ready}")),
                        cx,
                        |window, cx| {
                        let menu = PopupMenu::build(window, cx, |menu, _, _| {
                            let rename =
                                PopupMenuItem::new("重命名分组").disabled(!ready).on_click({
                                    let (view, id) = (view.clone(), id.to_string());
                                    move |_, window, cx| {
                                        let _ = view.update(cx, |view, cx| {
                                            view.edit_workspace_group(Some(&id), window, cx);
                                        });
                                    }
                                });
                            let delete = PopupMenuItem::new("删除分组")
                                .icon(Icon::new(AppIcon::Trash2))
                                .disabled(!ready)
                                .danger().on_click({
     let (view,id,title)=(view.clone(),id.clone(),delete_title.clone());
     move |_,window,cx| {
        let id=id.clone();
        let _=view.update(cx,|_,cx|{
            let answer=window.prompt(PromptLevel::Warning,&title, Some("组内工作区将移至顶层，保留全部会话。"), &[PromptButton::cancel("取消"),PromptButton::new("删除")],cx);
            cx.spawn_in(window,async move |view,cx|{
                if answer.await==Ok(1) {
                    let _=view.update_in(cx, |view,_,cx| {
                        if let Some(runtime)=&view.runtime {
                            match runtime.delete_workspace_group(&id) {
                                Ok(()) => view.toast(ToastKind::Success,"已删除分组",cx),
                                Err(error)=>view.toast(ToastKind::Warning,format!("删除分组失败：{error}"),cx),
                            }
                        }
                    });
                }
            }).detach();
        });
     }
});
                            menu.item(rename).item(delete)
                        });
                        window
                            .subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                                let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                            })
                            .detach();
                        menu
                    })
                    .read(cx)
                    .clone();
                let focus = menu.focus_handle(cx);
                if !focus.contains_focused(window, cx) {
                    focus.focus(window, cx);
                }
                menu
            })
    }

    pub(super) fn edit_workspace_group(
        &mut self,
        group_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (edit, name) = if let Some(id) = group_id {
            let Some(group) = self
                .state
                .workspace_groups
                .iter()
                .find(|group| group.id == id)
            else {
                return;
            };
            (WorkspaceGroupEdit::Rename(id.into()), group.name.clone())
        } else {
            (WorkspaceGroupEdit::Create, String::new())
        };
        self.open_workspace_group_menu = None;
        self.show_workspace_path = false;
        self.workspace_group_edit = Some(edit);
        self.workspace_group_name.update(cx, |input, cx| {
            input.set_value(name, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn cancel_workspace_group_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.workspace_group_edit.take().is_none() {
            return false;
        }
        self.focus_composer(window, cx);
        cx.notify();
        true
    }

    pub(super) fn save_workspace_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(runtime), Some(edit)) = (&self.runtime, &self.workspace_group_edit) else {
            return;
        };
        let name = self.workspace_group_name.read(cx).value();
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let result = match edit {
            WorkspaceGroupEdit::Create => runtime.create_workspace_group(name).map(|_| ()),
            WorkspaceGroupEdit::Rename(id) => runtime.rename_workspace_group(id, name),
        };
        match result {
            Ok(()) => {
                self.cancel_workspace_group_edit(window, cx);
            }
            Err(error) => self.toast(ToastKind::Warning, format!("保存分组失败：{error}"), cx),
        }
    }

    pub(super) fn workspace_group_editor(&self, cx: &Context<Self>) -> Div {
        let palette = Palette::current(cx);
        v_flex()
            .debug_selector(|| "workspace-group-editor".into())
            .px(px(10.))
            .py_1()
            .gap_1()
            .child(
                Styled::h(Input::new(&self.workspace_group_name), px(30.))
                    .w_full()
                    .bg(palette.canvas_bg)
                    .aria_label("分组名称"),
            )
            .child(
                h_flex()
                    .self_end()
                    .gap_1()
                    .child(
                        Button::new("cancel-workspace-group")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.cancel_workspace_group_edit(window, cx);
                            })),
                    )
                    .child(
                        Button::new("save-workspace-group")
                            .primary()
                            .small()
                            .label(
                                if matches!(
                                    self.workspace_group_edit,
                                    Some(WorkspaceGroupEdit::Create)
                                ) {
                                    "新建"
                                } else {
                                    "保存"
                                },
                            )
                            .disabled(self.workspace_group_name.read(cx).value().trim().is_empty())
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.save_workspace_group(window, cx);
                            })),
                    ),
            )
    }

    pub(super) fn top_level_workspace_drop(&self, cx: &Context<Self>) -> Stateful<Div> {
        let palette = Palette::current(cx);
        h_flex()
            .id("workspace-drop-top-level")
            .debug_selector(|| "workspace-drop-top-level".into())
            .mt_2()
            .h(px(26.))
            .justify_center()
            .rounded(RADIUS_CONTROL)
            .border_1()
            .border_color(palette.control_border)
            .child(
                Label::new("移到顶层")
                    .text_size(px(11.))
                    .text_color(palette.text_secondary),
            )
            .drag_over::<WorkspaceDrag>(move |style, _, _, _| {
                style.border_color(palette.accent).bg(palette.selection())
            })
            .on_drop(cx.listener(|view, drag: &WorkspaceDrag, _, cx| {
                view.move_sidebar_workspace(&drag.id, None, None, cx);
            }))
    }

    pub(super) fn toggle_workspace_group(&mut self, id: &str) {
        if !self.collapsed_workspace_groups.remove(id) {
            self.collapsed_workspace_groups.insert(id.into());
        }
        self.persist_sidebar_collapse();
    }

    fn move_sidebar_workspace(
        &mut self,
        workspace: &str,
        group: Option<&str>,
        before: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if let Some(runtime) = &self.runtime {
            match runtime.move_workspace(workspace, group, before) {
                Ok(()) => {
                    if group.is_some_and(|group| self.collapsed_workspace_groups.remove(group)) {
                        self.persist_sidebar_collapse();
                    }
                    cx.notify();
                }
                Err(error) => {
                    self.toast(ToastKind::Warning, format!("移动工作区失败：{error}"), cx)
                }
            }
        }
    }

    fn place_sidebar_workspace(
        &mut self,
        dragged: &str,
        target: &str,
        before: bool,
        cx: &mut Context<Self>,
    ) {
        if dragged == target {
            return;
        }
        let Some(index) = self
            .state
            .workspaces
            .iter()
            .position(|workspace| workspace.id == target)
        else {
            return;
        };
        let group = self.state.workspaces[index].group_id.clone();
        let next = if before {
            Some(target.to_owned())
        } else {
            self.state.workspaces[index + 1..]
                .iter()
                .find(|workspace| workspace.group_id == group && workspace.id != dragged)
                .map(|workspace| workspace.id.clone())
        };
        self.move_sidebar_workspace(dragged, group.as_deref(), next.as_deref(), cx);
    }

    fn reorder_sidebar_workspace_group(
        &mut self,
        dragged: &str,
        target: &str,
        before: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.runtime.as_ref().filter(|_| dragged != target) else {
            return;
        };
        let mut ids: Vec<_> = self
            .state
            .workspace_groups
            .iter()
            .map(|group| group.id.clone())
            .collect();
        ids.retain(|group| group != dragged);
        let Some(index) = ids.iter().position(|group| group == target) else {
            return;
        };
        ids.insert(index + usize::from(!before), dragged.to_owned());
        if let Err(error) = runtime.reorder_workspace_groups(&ids) {
            self.toast(ToastKind::Warning, format!("调整分组顺序失败：{error}"), cx);
        }
    }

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
        let draggable = self.runtime.is_some();
        let workspace_drop = self.is_sidebar_dragging(SidebarDragKind::Workspace, cx);
        let drag_view = cx.weak_entity();
        let state = if collapsed { "已折叠" } else { "已展开" };
        let chevron = super::motion::chevron(
            SharedString::from(format!("workspace-chevron:{id}")),
            !collapsed,
            window,
            cx,
        );
        let label = match activity {
            Some((status, _)) => format!("{}，{state}，{status}", workspace.name),
            None => format!("{}，{state}", workspace.name),
        };
        h_flex()
            .id("workspace-header")
            .debug_selector(|| format!("workspace-header:{id}"))
            .w_full()
            .h(px(28.))
            .gap(px(2.))
            .relative()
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
            .when(draggable, |row| {
                row.on_drag(
                    WorkspaceDrag {
                        id: workspace.id.clone(),
                        name: workspace.name.clone(),
                    },
                    move |drag, _, _, cx| {
                        start_sidebar_drag_preview(
                            drag_view.clone(),
                            SidebarDragKind::Workspace,
                            drag.name.clone(),
                            AppIcon::FolderClosed,
                            cx,
                        )
                    },
                )
            })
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
                            .child(chevron.size(px(11.)).flex_shrink_0())
                            .child(
                                Icon::new(if collapsed {
                                    AppIcon::FolderClosed
                                } else {
                                    AppIcon::FolderOpen
                                })
                                .size(px(14.))
                                .flex_shrink_0(),
                            )
                            .child(
                                Label::new(workspace.name.replace(['\r', '\n'], " "))
                                    .whitespace_nowrap()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .line_height(px(18.))
                                    .text_color(palette.text_primary)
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
            .when(workspace_drop, |row| {
                row.children(sidebar_drop_edges(
                    palette.accent,
                    {
                        let id = workspace.id.clone();
                        move |drag: &WorkspaceDrag| drag.id != id
                    },
                    {
                        let (view, id) = (cx.weak_entity(), workspace.id.clone());
                        move |drag, before, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.place_sidebar_workspace(&drag.id, &id, before, cx);
                            });
                        }
                    },
                ))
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
        let group_id = workspace.group_id.clone();
        let other_groups = self
            .state
            .workspace_groups
            .iter()
            .filter(|group| group_id.as_deref() != Some(group.id.as_str()))
            .map(|group| (group.id.clone(), group.name.clone()))
            .collect::<Vec<_>>();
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
                let menu = window.use_keyed_state(SharedString::from(format!("workspace-menu:{id}:{default:?}:{runners:?}:{group_id:?}:{other_groups:?}")), cx, |window, cx| {
                    let menu = PopupMenu::build(window, cx, |menu, window, cx| {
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
                        let mut menu = menu.separator();
                        if ready && !other_groups.is_empty() {
                            let (view, id, groups) = (view.clone(), id.clone(), other_groups.clone());
                            menu = menu.submenu("移动到分组", window, cx, move |menu, _, _| {
                                groups.iter().fold(menu, |menu, (group_id, name)| {
                                    let (view, id, group_id) = (view.clone(), id.clone(), group_id.clone());
                                    menu.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                                        let _ = view.update(cx, |view, cx| {
                                            view.move_sidebar_workspace(&id, Some(&group_id), None, cx);
                                        });
                                    }))
                                })
                            });
                        }
                        if ready && group_id.is_some() {
                            let (view, id) = (view.clone(), id.clone());
                            menu = menu.item(PopupMenuItem::new("移出分组").on_click(move |_, _, cx| {
                                let _ = view.update(cx, |view, cx| {
                                    view.move_sidebar_workspace(&id, None, None, cx);
                                });
                            }));
                        }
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
                                            view.confirm_removal(Removal::Workspace(id.clone()), &format!("移除工作区「{name}」？"), window, cx);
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
        self.workspace_group_edit = None;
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

    pub(super) fn confirm_removal(
        &mut self,
        target: Removal,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        if !self.pending_removals.insert(target.clone()) {
            return;
        }
        let (hint, button, action, success) = match target {
            Removal::Session(_) => (
                "删除后无法恢复此会话的本地记录。",
                "删除",
                "删除会话",
                "已删除会话",
            ),
            Removal::Workspace(_) => (
                "此工作区在 Tether 中的会话和记录将被删除。",
                "移除",
                "移除工作区",
                "已移除工作区",
            ),
        };
        let decision = window.prompt(
            PromptLevel::Warning,
            title,
            Some(hint),
            &[PromptButton::cancel("取消"), PromptButton::new(button)],
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            let result = if decision.await == Ok(1) {
                let item = target.clone();
                Some(
                    cx.background_spawn(async move {
                        match item {
                            Removal::Session(id) => runtime.delete_session(&id),
                            Removal::Workspace(id) => runtime.remove_workspace(&id),
                        }
                    })
                    .await,
                )
            } else {
                None
            };
            let _ = view.update_in(cx, |view, _, cx| {
                view.pending_removals.remove(&target);
                match result {
                    Some(Ok(())) => view.toast(ToastKind::Success, success, cx),
                    Some(Err(error)) => {
                        view.toast(ToastKind::Warning, format!("{action}失败：{error}"), cx)
                    }
                    None => {}
                }
            });
        })
        .detach();
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Removal {
    Session(String),
    Workspace(String),
}
