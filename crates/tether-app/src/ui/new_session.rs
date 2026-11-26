use std::rc::Rc;

use gpui_kit::{
    base::{h_flex, v_flex, StyledExt},
    component::{
        button::{Button, ButtonVariants},
        label::Label,
        menu::{DropdownMenu, PopupMenuItem},
        ActiveTheme, Disableable, Icon,
    },
    prelude::FluentBuilder as _,
    *,
};
use tether_core::{RunnerInfo, Session, SessionOrigin, SessionStatus, Workspace};
use uuid::Uuid;

use crate::icons::AppIcon;

use super::{palette::Palette, toast::ToastKind, TetherWindow, View};

#[derive(Clone, Default)]
pub(super) struct DraftOptions {
    pub(super) runner_id: Option<String>,
    pub(super) model: Option<String>,
    pub(super) thinking_level: Option<String>,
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
        Self {
            runner_id: Some(runner.id.clone()),
            model,
            thinking_level,
        }
    }
}

impl From<&Session> for DraftOptions {
    fn from(session: &Session) -> Self {
        Self {
            runner_id: Some(session.runner_id.clone()),
            model: session.model.clone(),
            thinking_level: session.thinking_level.clone(),
        }
    }
}

pub(super) struct SessionDraft {
    pub(super) id: String,
    pub(super) workspace_id: String,
    pub(super) options: DraftOptions,
}

#[derive(Clone, Copy)]
enum SessionOption {
    Model,
    ThinkingLevel,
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
        let new_draft = self.session_draft.is_none();
        if new_draft {
            let Some(workspace_id) = workspace_id
                .or_else(|| {
                    self.state
                        .active()
                        .map(|row| row.session.workspace_id.as_str())
                })
                .or_else(|| {
                    self.state
                        .workspaces
                        .first()
                        .map(|workspace| workspace.id.as_str())
                })
            else {
                return;
            };
            self.session_draft = Some(SessionDraft {
                id: Uuid::new_v4().to_string(),
                workspace_id: workspace_id.into(),
                options: DraftOptions::default(),
            });
        }
        if new_draft || self.state.active().is_some() {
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
            self.session_draft.as_mut().unwrap().options = options.clone();
        }
        if let Some(workspace_id) = workspace_id {
            self.session_draft.as_mut().unwrap().workspace_id = workspace_id.into();
        }
        if new_draft || workspace_id.is_some() {
            let runner = self
                .draft_workspace()
                .and_then(|workspace| workspace.default_runner.as_ref())
                .filter(|id| {
                    self.state
                        .runners
                        .iter()
                        .any(|runner| runner.available && runner.id == **id)
                })
                .cloned();
            if let Some(runner) = runner {
                self.session_draft.as_mut().unwrap().options.runner_id = Some(runner);
            }
        }
        self.validate_draft_options();
        self.state.clear_selection();
        self.set_view(View::Command, window, cx);
        self.focus_composer(window, cx);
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
        let (Some(runtime), Some(draft)) = (&self.runtime, &self.session_draft) else {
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
        let session = match runtime.create_session(
            &draft.workspace_id,
            &runner.id,
            SessionOrigin::Local,
            title,
            options.model.clone(),
            options.thinking_level.clone(),
        ) {
            Ok(session) => session,
            Err(error) => {
                self.toast(ToastKind::Warning, format!("创建会话失败：{error}"), cx);
                return;
            }
        };
        self.collapsed_workspaces.remove(&session.workspace_id);
        let id = session.id.clone();
        let mut images = self.draft_images.remove(&draft.id).unwrap_or_default();
        self.drafts.remove(&draft.id);
        self.session_draft = None;
        self.open_overlays.clear();
        self.open_session_menu = None;
        self.state.select_created(session);
        let result = self
            .state
            .submit_prompt_with_images(runtime, text, &mut images);
        if matches!(result, Ok(true)) {
            self.last_draft_options = Some(options);
        }
        let input = self.draft(&id, window, cx);
        input.update(cx, |input, cx| {
            if result.is_err() {
                input.set_value(text, window, cx);
            }
            input.focus(window, cx);
        });
        if let Err(error) = result {
            self.draft_images.insert(id, images);
            self.toast(ToastKind::Warning, format!("发送失败：{error}"), cx);
        }
        self.timeline_scroll.scroll_to_bottom();
        cx.notify();
    }

    pub(super) fn empty_console(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let content = if let Some(error) = &self.startup_error {
            v_flex()
                .gap_2()
                .items_center()
                .child(Label::new("无法启动本地运行时").text_lg().font_semibold())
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
                .gap_3()
                .child(
                    Icon::new(AppIcon::FolderClosed)
                        .size(px(24.))
                        .text_color(theme.muted_foreground),
                )
                .child(Label::new("添加工作区以开始").text_lg().font_semibold())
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
                .gap_3()
                .child(
                    Label::new(if self.state.sessions.is_empty() {
                        "还没有会话"
                    } else {
                        "选择一个会话"
                    })
                    .text_lg()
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
            workspace.name.clone().into(),
            None,
            Some(&workspace.id),
            choices,
            false,
            |view, value, cx| {
                if let Some(draft) = &mut view.session_draft {
                    draft.workspace_id = value;
                    cx.notify();
                }
            },
            cx,
        ))
    }

    pub(super) fn composer_options(
        &self,
        id: &str,
        session: Option<&Session>,
        runner: Option<&RunnerInfo>,
        cx: &Context<Self>,
    ) -> Div {
        let draft = self.session_draft.as_ref().filter(|_| session.is_none());
        let (model, level) = session
            .map(|session| (session.model.as_deref(), session.thinking_level.as_deref()))
            .or_else(|| {
                draft.zip(runner).map(|(draft, runner)| {
                    (
                        draft.options.model.as_deref().filter(|model| {
                            runner.detected_models.iter().any(|item| item == model)
                        }),
                        draft.options.thinking_level.as_deref(),
                    )
                })
            })
            .unwrap_or_default();
        let runner_id = runner
            .map(|runner| runner.id.as_str())
            .or_else(|| session.map(|session| session.runner_id.as_str()));
        let runner_title = if let Some(id) = runner_id {
            self.state.runner_display_name(id)
        } else if self.state.detecting {
            "探测执行器…"
        } else {
            "暂无可用执行器"
        };
        let runner_title: SharedString = runner_title.to_owned().into();
        let runner_icon = runner_id.map(|id| self.runner_icon(id, px(13.), cx));
        let runners: Vec<_> = self
            .state
            .runners
            .iter()
            .filter(|runner| draft.is_some() && runner.available)
            .map(|runner| (runner.id.clone(), runner.display_name.clone().into()))
            .collect();
        let runner_control = if runners.len() > 1 {
            composer_choice(
                id,
                "CLI 执行器",
                runner_title,
                runner_icon,
                runner_id,
                runners,
                false,
                |view, value, cx| {
                    if let Some(runner) = view
                        .state
                        .runners
                        .iter()
                        .find(|runner| value == runner.id && runner.available)
                    {
                        if let Some(draft) = &mut view.session_draft {
                            draft.options = draft.options.for_runner(runner);
                            view.last_draft_options = Some(draft.options.clone());
                            cx.notify();
                        }
                    }
                },
                cx,
            )
        } else {
            h_flex()
                .min_w_0()
                .max_w(px(110.))
                .px_1()
                .gap(px(3.))
                .children(runner_icon)
                .child(
                    Label::new(runner_title)
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(Palette::current(cx).text_secondary),
                )
                .into_any_element()
        };

        let running = session.is_some_and(|session| session.status == SessionStatus::Running);
        let models: Vec<_> = runner
            .into_iter()
            .flat_map(|runner| &runner.detected_models)
            .map(|model| (model.clone(), model.clone().into()))
            .collect();
        let model_control = composer_choice(
            id,
            "模型",
            model.unwrap_or("选择模型").to_owned().into(),
            None,
            model,
            models,
            running,
            |view, value, cx| view.set_composer_option(SessionOption::Model, value, cx),
            cx,
        );
        let thinking_levels = runner
            .zip(model)
            .map(|(runner, model)| runner.thinking_levels_for(Some(model)))
            .unwrap_or_default();
        let thinking_control = (!thinking_levels.is_empty()).then(|| {
            let level = level.filter(|level| thinking_levels.iter().any(|item| item == level));
            let levels = thinking_levels
                .iter()
                .map(|level| (level.clone(), thinking_label(level).to_owned().into()))
                .collect();
            composer_choice(
                id,
                "思考程度",
                level.map_or("选择思考", thinking_label).to_owned().into(),
                None,
                level,
                levels,
                running,
                |view, value, cx| view.set_composer_option(SessionOption::ThinkingLevel, value, cx),
                cx,
            )
        });
        h_flex()
            .min_w_0()
            .gap_1()
            .child(runner_control)
            .child(model_control)
            .children(thinking_control)
    }

    fn set_composer_option(
        &mut self,
        option: SessionOption,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.composer_id() else { return };
        let session = self.state.active().map(|row| &row.session);
        let (model, level) = if let Some(session) = session {
            (&session.model, &session.thinking_level)
        } else if let Some(draft) = &self.session_draft {
            (&draft.options.model, &draft.options.thinking_level)
        } else {
            return;
        };
        let (model, level) = match option {
            SessionOption::Model => {
                let level = level.clone().filter(|level| {
                    self.composer_runner(id).is_some_and(|runner| {
                        runner.thinking_levels_for(Some(&value)).contains(level)
                    })
                });
                (Some(value), level)
            }
            SessionOption::ThinkingLevel => (model.clone(), Some(value)),
        };
        if let Some(session) = session {
            let Some(runtime) = &self.runtime else { return };
            match runtime.update_session_options(&session.id, model, level) {
                Ok(session) => {
                    self.last_draft_options = Some(DraftOptions::from(&session));
                    self.state.upsert_session(session);
                }
                Err(error) => {
                    self.toast(ToastKind::Warning, format!("切换会话参数失败：{error}"), cx)
                }
            }
        } else if let Some(draft) = &mut self.session_draft {
            draft.options.model = model;
            draft.options.thinking_level = level;
            self.last_draft_options = Some(draft.options.clone());
        }
        cx.notify();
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

fn thinking_label(level: &str) -> &str {
    match level {
        "low" => "低",
        "medium" => "中",
        "high" => "高",
        "xhigh" => "极高",
        "max" => "最高",
        "ultra" => "极限",
        level => level,
    }
}

#[allow(clippy::too_many_arguments)]
fn composer_choice(
    id: &str,
    label: &'static str,
    title: SharedString,
    icon: Option<AnyElement>,
    selected: Option<&str>,
    options: Vec<(String, SharedString)>,
    disabled: bool,
    update: impl Fn(&mut TetherWindow, String, &mut Context<TetherWindow>) + 'static,
    cx: &Context<TetherWindow>,
) -> AnyElement {
    let disabled = disabled || options.is_empty();
    let title_with_label = format!("{label}，{title}");
    let color = Palette::current(cx).text_secondary;
    let color = if disabled { color.opacity(0.55) } else { color };
    let trigger = Button::new(label)
        .debug_selector(|| label.into())
        .ghost()
        .h(px(28.))
        .w_full()
        .min_w_0()
        .px_1()
        .accessibility_label(title_with_label.clone())
        .tooltip(title_with_label)
        .disabled(disabled)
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
                .when(!disabled, |this| {
                    this.child(
                        Icon::new(AppIcon::ChevronDown)
                            .size(px(11.))
                            .text_color(color)
                            .flex_shrink_0(),
                    )
                }),
        );
    let control = v_flex().min_w(px(28.)).max_w(px(140.));
    if disabled {
        return control.child(trigger).into_any_element();
    }
    let selected = selected.map(str::to_owned);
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
                            let checked = selected.as_ref() == Some(value);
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
