use std::rc::Rc;

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        menu::{DropdownMenu, PopupMenuItem},
        ActiveTheme, Icon,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{RunnerInfo, Session, SessionOrigin, SessionStatus, SessionUpdate, Workspace};
use uuid::Uuid;

use crate::icons::AppIcon;

use super::{
    model_picker::ModelPicker,
    palette::{Palette, RADIUS_CONTROL},
    settings::{permission_label, PERMISSION_MODES},
    toast::ToastKind,
    TetherWindow, View,
};

#[cfg(test)]
use super::model_picker::thinking_label;

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct DraftOptions {
    pub(super) runner_id: Option<String>,
    pub(super) model: Option<String>,
    pub(super) thinking_level: Option<String>,
    pub(super) service_tier: Option<String>,
}

impl DraftOptions {
    pub(super) fn for_runner(&self, runner: &RunnerInfo) -> Self {
        let model = self
            .model
            .clone()
            .filter(|model| runner.detected_models.contains(model));
        let thinking_level = model.as_deref().and_then(|model| {
            self.thinking_level
                .as_ref()
                .filter(|level| runner.thinking_levels_for(Some(model)).contains(level))
                .cloned()
        });
        let service_tier = model.as_deref().and_then(|model| {
            self.service_tier
                .as_ref()
                .filter(|id| {
                    runner
                        .service_tiers_for(Some(model))
                        .iter()
                        .any(|tier| &tier.id == *id)
                })
                .cloned()
                .or_else(|| {
                    runner
                        .default_service_tier_for(Some(model))
                        .map(str::to_owned)
                })
        });
        Self {
            runner_id: Some(runner.id.clone()),
            model,
            thinking_level,
            service_tier,
        }
    }
}

impl From<&Session> for DraftOptions {
    fn from(session: &Session) -> Self {
        Self {
            runner_id: Some(session.runner_id.clone()),
            model: session.model.clone(),
            thinking_level: session.thinking_level.clone(),
            service_tier: session.service_tier.clone(),
        }
    }
}

pub(super) struct SessionDraft {
    pub(super) id: String,
    pub(super) workspace_id: String,
    pub(super) options: DraftOptions,
}

impl TetherWindow {
    pub(super) fn begin_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.begin_session_in_workspace(None, window, cx);
    }

    pub(super) fn begin_session_in_workspace(
        &mut self,
        workspace_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.runtime.is_none() {
            return;
        }
        let Some(workspace_id) = workspace_id
            .map(str::to_owned)
            .or_else(|| {
                self.state
                    .active()
                    .map(|row| row.session.workspace_id.clone())
            })
            .or_else(|| {
                self.session_draft
                    .as_ref()
                    .map(|draft| draft.workspace_id.clone())
            })
            .or_else(|| {
                self.state
                    .workspaces
                    .first()
                    .map(|workspace| workspace.id.clone())
            })
        else {
            return;
        };
        if let Some(row) = self.state.active() {
            self.draft_return_session = Some(row.session.id.clone());
        }
        self.plugins.select_session_tab();
        self.activate_workspace_draft(workspace_id, cx);
        self.state.clear_selection();
        self.set_view(View::Command, window, cx);
        self.focus_composer(window, cx);
    }

    fn activate_workspace_draft(&mut self, workspace_id: String, cx: &App) {
        // 文本编辑器和附件都以草稿 ID 为键，切换工作区时一起保留，不能改写原草稿的归属。
        if let Some(draft) = self.session_draft.take() {
            self.parked_drafts.insert(draft.workspace_id.clone(), draft);
        }
        let parked = self.parked_drafts.remove(&workspace_id);
        // 从已有会话新建时，空草稿继续沿用最近一次模型选择。
        let use_defaults = parked.as_ref().is_none_or(|draft| {
            self.state.active().is_some()
                && self.drafts[&draft.id].read(cx).value().is_empty()
                && self.draft_images.get(&draft.id).is_none_or(Vec::is_empty)
        });
        let mut draft = parked.unwrap_or_else(|| SessionDraft {
            id: Uuid::new_v4().to_string(),
            workspace_id,
            options: DraftOptions::default(),
        });
        if use_defaults {
            let options = self.last_draft_options.get_or_insert_with(|| {
                self.state
                    .sessions
                    .iter()
                    .map(|row| &row.session)
                    .filter(|session| {
                        session.origin == SessionOrigin::Local && session.model.is_some()
                    })
                    .max_by_key(|session| (session.updated_at_ms, session.created_at_ms))
                    .map(DraftOptions::from)
                    .unwrap_or_default()
            });
            draft.options.clone_from(options);
            if let Some(runner) = self
                .state
                .workspaces
                .iter()
                .find(|workspace| workspace.id == draft.workspace_id)
                .and_then(|workspace| workspace.default_runner.as_ref())
                .filter(|id| {
                    self.state
                        .runners
                        .iter()
                        .any(|runner| runner.available && runner.id == **id)
                })
            {
                draft.options.runner_id = Some(runner.clone());
            }
        }
        self.session_draft = Some(draft);
        self.validate_draft_options();
    }

    pub(super) fn draft_workspace(&self) -> Option<&Workspace> {
        let draft = self.session_draft.as_ref()?;
        self.state
            .workspaces
            .iter()
            .find(|workspace| workspace.id == draft.workspace_id)
    }

    pub(super) fn draft_runner(&self, draft: &SessionDraft) -> Option<&RunnerInfo> {
        let available = self.state.runners.iter().filter(|runner| runner.available);
        let workspace_default = self
            .draft_workspace()
            .and_then(|workspace| workspace.default_runner.as_deref());
        [draft.options.runner_id.as_deref(), workspace_default]
            .into_iter()
            .flatten()
            .find_map(|id| available.clone().find(|runner| runner.id == id))
            .or_else(|| available.clone().next())
    }

    pub(super) fn validate_draft_options(&mut self) {
        if let Some(options) = self
            .session_draft
            .as_ref()
            .and_then(|draft| Some(draft.options.for_runner(self.draft_runner(draft)?)))
        {
            self.session_draft.as_mut().unwrap().options = options;
        }
    }

    pub(super) fn submit_new_session(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(runtime), Some(draft)) = (self.runtime.clone(), &self.session_draft) else {
            return;
        };
        let runner = self.draft_runner(draft);
        if let Some(reason) = missing_composer_requirement(
            runner,
            draft.options.model.as_deref(),
            draft.options.thinking_level.as_deref(),
            true,
        ) {
            self.toast(ToastKind::Warning, reason, cx);
            return;
        }
        let Some(runner) = runner else { return };
        let has_images = self
            .draft_images
            .get(&draft.id)
            .is_some_and(|images| !images.is_empty());
        if text.trim().is_empty() && !has_images {
            return;
        }
        if has_images && !runner.supports_images {
            self.toast(ToastKind::Warning, "当前执行器不支持图片", cx);
            return;
        }
        let title: String = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("图片消息")
            .chars()
            .take(60)
            .collect();
        let options = draft.options.for_runner(runner);
        let session = match runtime.create_session_with_options(
            &draft.workspace_id,
            &runner.id,
            SessionOrigin::Local,
            title,
            None,
            options.model.clone(),
            options.thinking_level.clone(),
            options.service_tier.clone(),
            None,
            None,
        ) {
            Ok(session) => session,
            Err(error) => {
                self.toast(ToastKind::Warning, format!("创建会话失败：{error}"), cx);
                return;
            }
        };
        let id = session.id.clone();
        let draft_id = draft.id.clone();
        self.expand_session_workspace(&session.workspace_id);
        let images = self.draft_images.remove(&draft_id).unwrap_or_default();
        self.drafts.remove(&draft_id);
        self.session_draft = None;
        self.open_overlays.retain(|key| {
            matches!(
                key.as_str(),
                "plugin-popover" | "plugin-dialog" | "plugin-right-panel" | "plugin-modal"
            )
        });
        self.open_session_menu = None;
        self.state.select_created(session);
        self.draft_return_session = None;
        let input = self.draft(&id, window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        if has_images {
            self.draft_images.insert(id.clone(), images);
            input.update(cx, |input, cx| input.set_value(text, window, cx));
            self.last_draft_options = Some(options);
            self.submit_draft_images(id, text.to_owned(), None, window, cx);
        } else {
            match self
                .state
                .submit_prompt_with_images(&runtime, text, &mut Vec::new())
            {
                Ok(true) => self.last_draft_options = Some(options),
                Err(error) => {
                    input.update(cx, |input, cx| input.set_value(text, window, cx));
                    self.toast(ToastKind::Warning, format!("发送失败：{error}"), cx);
                }
                Ok(false) => {}
            }
        }
        cx.notify();
    }

    pub(super) fn empty_console(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let content = if let Some(error) = &self.startup_error {
            v_flex()
                .gap_2()
                .items_center()
                .child(
                    Label::new("无法启动本地运行时")
                        .text_size(px(20.))
                        .font_semibold(),
                )
                .child(
                    Label::new(error.clone())
                        .text_sm()
                        .text_center()
                        .text_color(theme.muted_foreground),
                )
        } else if self.runtime.is_none() {
            v_flex().child(Label::new("正在读取本地数据…").text_color(theme.muted_foreground))
        } else if self.state.workspaces.is_empty() {
            v_flex()
                .items_center()
                .gap_4()
                .child(
                    Icon::new(AppIcon::FolderClosed)
                        .size(px(24.))
                        .text_color(theme.muted_foreground),
                )
                .child(
                    Label::new("添加工作区以开始")
                        .text_size(px(20.))
                        .font_semibold(),
                )
                .child(
                    h_flex()
                        .justify_center()
                        .flex_wrap()
                        .gap_2()
                        .pt_1()
                        .child(self.choose_directory_button("empty-choose-directory", true, cx))
                        .child(
                            Button::new("empty-workspace-path")
                                .ghost()
                                .label("手动输入路径")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.focus_workspace_path(window, cx);
                                })),
                        ),
                )
        } else {
            v_flex()
                .items_center()
                .gap_4()
                .child(
                    Label::new(if self.state.sessions.is_empty() {
                        "还没有会话"
                    } else {
                        "选择一个会话"
                    })
                    .text_size(px(20.))
                    .font_semibold(),
                )
                .child(
                    h_flex()
                        .justify_center()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Button::new("empty-new-session")
                                .primary()
                                .icon(Icon::new(AppIcon::Plus))
                                .label("新建会话")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.begin_session(window, cx)
                                })),
                        )
                        .child(
                            Button::new("empty-manage-workspaces")
                                .ghost()
                                .label("管理工作区")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.show_view(View::Settings, window, cx)
                                })),
                        ),
                )
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .justify_center()
            .items_center()
            .px_6()
            .child(content.w_full().max_w(px(460.)))
    }

    pub(super) fn composer_workspace(&self, id: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let workspace = self
            .draft_workspace()
            .filter(|_| self.state.workspaces.len() > 1)?;
        let choices = self
            .state
            .workspaces
            .iter()
            .map(|workspace| {
                let label = if self
                    .state
                    .workspaces
                    .iter()
                    .any(|other| other.id != workspace.id && other.name == workspace.name)
                {
                    workspace.path.display().to_string()
                } else {
                    workspace.name.clone()
                };
                (workspace.id.clone(), label.into())
            })
            .collect();
        Some(composer_choice(
            id,
            "工作区",
            (workspace.id.clone(), workspace.name.clone().into()),
            None,
            choices,
            |view, value, cx| {
                view.activate_workspace_draft(value, cx);
                cx.notify();
            },
            cx,
        ))
    }

    pub(super) fn composer_permission(
        &self,
        id: &str,
        session: Option<&Session>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let palette = Palette::current(cx);
        let lock = Icon::new(AppIcon::LockKeyhole)
            .size(px(13.))
            .flex_shrink_0()
            .text_color(palette.text_secondary);
        if let Some(mode) = session.and_then(|row| row.permission_mode) {
            let title = permission_label(mode);
            let tip = format!("当前会话单独设置为「{title}」，不随全局权限变化");
            return h_flex()
                .id("session-permission")
                .debug_selector(|| "session-permission".into())
                .h(px(28.))
                .gap_1()
                .px_2()
                .rounded(RADIUS_CONTROL)
                .bg(palette.soft_bg)
                .text_color(palette.text_secondary)
                .flex_shrink_0()
                .child(lock)
                .child(Label::new(title).text_size(px(12.)))
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .into_any_element();
        }
        composer_choice(
            id,
            "全局权限",
            (
                self.permission_mode,
                permission_label(self.permission_mode).into(),
            ),
            Some(lock.into_any_element()),
            PERMISSION_MODES
                .into_iter()
                .map(|mode| (mode, permission_label(mode).into()))
                .collect(),
            TetherWindow::set_global_permission,
            cx,
        )
    }

    pub(super) fn composer_options(
        &self,
        id: &str,
        session: Option<&Session>,
        runner: Option<&RunnerInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selection = session
            .map(DraftOptions::from)
            .or_else(|| {
                self.session_draft
                    .as_ref()
                    .zip(runner)
                    .map(|(draft, runner)| draft.options.for_runner(runner))
            })
            .unwrap_or_default();
        let id_for_change = id.to_owned();
        ModelPicker {
            key: format!("composer-model-picker/{id}").into(),
            selection,
            state: self.composer_picker.clone(),
            console: &self.state,
            allow_runner_switch: session.is_none(),
            allow_default: false,
            disabled: session.is_some_and(|session| session.status == SessionStatus::Running),
            full_width: false,
            placeholder: if runner.is_some() {
                "选择模型"
            } else if self.state.detecting {
                "探测执行器…"
            } else {
                "暂无可用执行器"
            },
            composer: Some(id),
            right_panel_triggers: None,
            popover_triggers: None,
        }
        .render(
            move |view, selection, cx| {
                if view.composer_id() != Some(id_for_change.as_str()) {
                    return;
                }
                if let Some(session) = view.state.active().map(|row| &row.session) {
                    let Some(runtime) = &view.runtime else { return };
                    if DraftOptions::from(session) == selection {
                        return;
                    }
                    match runtime.update_session(
                        &session.id,
                        SessionUpdate {
                            model: Some(selection.model),
                            thinking_level: Some(selection.thinking_level),
                            service_tier: Some(selection.service_tier),
                            ..SessionUpdate::default()
                        },
                    ) {
                        Ok(session) => {
                            view.last_draft_options = Some(DraftOptions::from(&session));
                            view.state.upsert_session(session);
                        }
                        Err(error) => {
                            view.toast(ToastKind::Warning, format!("切换会话参数失败：{error}"), cx)
                        }
                    }
                } else if let Some(draft) = &mut view.session_draft {
                    draft.options = selection;
                    view.last_draft_options = Some(draft.options.clone());
                }
            },
            window,
            cx,
        )
    }
}

pub(super) fn missing_composer_requirement(
    runner: Option<&RunnerInfo>,
    model: Option<&str>,
    thinking_level: Option<&str>,
    is_draft: bool,
) -> Option<&'static str> {
    let Some(runner) = runner.filter(|runner| runner.available) else {
        return Some("暂无可用执行器");
    };
    let Some(model) =
        model.filter(|model| !is_draft || runner.detected_models.iter().any(|item| item == model))
    else {
        return Some("请先选择模型");
    };
    let levels = runner.thinking_levels_for(Some(model));
    if !levels.is_empty()
        && !thinking_level.is_some_and(|level| levels.iter().any(|item| item == level))
    {
        return Some("请先选择思考程度");
    }
    None
}

fn composer_choice<T: Clone + PartialEq + 'static>(
    id: &str,
    label: &'static str,
    (selected, title): (T, SharedString),
    icon: Option<AnyElement>,
    options: Vec<(T, SharedString)>,
    update: impl Fn(&mut TetherWindow, T, &mut Context<TetherWindow>) + 'static,
    cx: &Context<TetherWindow>,
) -> AnyElement {
    let title_with_label = format!("{label}，{title}");
    let palette = Palette::current(cx);
    let color = palette.text_secondary;
    let trigger = Button::new(label)
        .debug_selector(|| label.into())
        .ghost()
        .h(px(28.))
        .w_full()
        .min_w_0()
        .px_2()
        .rounded(RADIUS_CONTROL)
        .bg(palette.soft_bg)
        .accessibility_label(title_with_label.clone())
        .tooltip(title_with_label)
        .child(
            h_flex()
                .min_w_0()
                .gap(px(3.))
                .children(icon)
                .child(
                    Label::new(title)
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(color),
                )
                .child(
                    Icon::new(AppIcon::ChevronDown)
                        .size(px(11.))
                        .text_color(color)
                        .flex_shrink_0(),
                ),
        );
    let control = v_flex().min_w(px(48.)).max_w(px(140.));
    let id = id.to_owned();
    let view = cx.weak_entity();
    let overlay_view = view.clone();
    let update = Rc::new(update);
    let restore_focus = {
        let view = view.clone();
        let id = id.clone();
        move |window: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |view, cx| {
                if view.composer_id() == Some(id.as_str()) {
                    view.focus_composer(window, cx);
                }
            });
        }
    };
    control
        .child(
            trigger
                .dropdown_menu_with_anchor(Anchor::BottomRight, move |menu, _, cx| {
                    TetherWindow::clear_overlay_on_menu_release(view.clone(), label, cx);
                    options.iter().fold(
                        menu.min_w(px(160.)).scrollable(true),
                        |menu, (value, label)| {
                            let checked = &selected == value;
                            let value = value.clone();
                            let view = view.clone();
                            let id = id.clone();
                            let update = update.clone();
                            menu.item(
                                PopupMenuItem::new(label.clone())
                                    .when(checked, |item| item.icon(Icon::new(AppIcon::Check)))
                                    .on_click(move |_, window, cx| {
                                        let _ = view.update(cx, |view, cx| {
                                            if view.composer_id() == Some(id.as_str()) {
                                                update(view, value.clone(), cx);
                                                view.focus_composer(window, cx);
                                            }
                                        });
                                    }),
                            )
                        },
                    )
                })
                .on_open_change(move |open, window, cx| {
                    let _ = overlay_view.update(cx, |view, cx| {
                        view.set_overlay_open(label, *open, cx);
                    });
                    if !open {
                        // 等待菜单的 DismissEvent 和本次点击的焦点处理结束。
                        window.defer(cx, restore_focus.clone());
                    }
                }),
        )
        .into_any_element()
}

#[cfg(test)]
pub(super) mod tests;
