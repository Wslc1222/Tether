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
use tether_core::{RunnerInfo, SessionOrigin};

use crate::icons::AppIcon;

use super::{details, TetherWindow, View};

pub(super) struct SessionForm {
    pub(super) workspace_id: String,
    runner_id: Option<String>,
    model: Option<String>,
}

impl SessionForm {
    fn model_for(&self, runner: &RunnerInfo) -> Option<String> {
        self.model
            .as_ref()
            .filter(|model| runner.detected_models.contains(model))
            .cloned()
    }
}

impl TetherWindow {
    pub(super) fn begin_session(&mut self, workspace_id: Option<&str>, cx: &mut Context<Self>) {
        let workspace_id = workspace_id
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
            });
        if let Some(workspace_id) = workspace_id {
            self.session_form = Some(SessionForm {
                workspace_id: workspace_id.into(),
                runner_id: None,
                model: None,
            });
            self.view = View::Command;
            self.feedback = None;
            cx.notify();
        }
    }

    pub(super) fn empty_console(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let content =
            if let Some(error) = &self.startup_error {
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
                        Label::new("新工作区默认为只读")
                            .text_sm()
                            .text_color(theme.muted_foreground),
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
                                    .on_click(
                                        cx.listener(|view, _, _, cx| view.begin_session(None, cx)),
                                    ),
                            )
                            .child(
                                Button::new("empty-manage-workspaces")
                                    .ghost()
                                    .label("管理工作区")
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.show_view(View::Settings, cx)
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

    pub(super) fn new_session_form(&self, form: &SessionForm, cx: &Context<Self>) -> Div {
        let runner = self.form_runner(form);
        let workspaces = self
            .state
            .workspaces
            .iter()
            .map(|workspace| {
                // 全路径让同名目录在点选时也可区分。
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
        let runners = self
            .state
            .runners
            .iter()
            .filter(|runner| runner.available)
            .map(|runner| (runner.id.clone(), runner.display_name.clone().into()))
            .collect();
        let mut models = Vec::new();
        let mut selected_model = None;
        if let Some(runner) = runner {
            models.push((None, "默认模型".into()));
            models.extend(
                runner
                    .detected_models
                    .iter()
                    .map(|model| (Some(model.clone()), model.clone().into())),
            );
            selected_model = form.model_for(runner);
        }
        let runner_placeholder = if self.state.detecting {
            "正在探测…"
        } else {
            "暂无可用执行器"
        };

        v_flex().flex_1().min_h_0().child(
            details().py_6().child(
                v_flex()
                    .w_full()
                    .max_w(px(440.))
                    .mx_auto()
                    .gap_4()
                    .child(choice(
                        "工作区",
                        workspaces,
                        Some(&form.workspace_id),
                        "选择工作区",
                        |form, workspace| form.workspace_id = workspace,
                        cx,
                    ))
                    .child(choice(
                        "执行器",
                        runners,
                        runner.map(|runner| &runner.id),
                        runner_placeholder,
                        |form, runner| {
                            if form.runner_id.as_ref() != Some(&runner) {
                                form.model = None;
                                form.runner_id = Some(runner);
                            }
                        },
                        cx,
                    ))
                    .child(choice(
                        "模型",
                        models,
                        Some(&selected_model),
                        "默认模型",
                        |form, model| form.model = model,
                        cx,
                    ))
                    .when(runner.is_none() && !self.state.detecting, |this| {
                        this.child(
                            Button::new("runner-settings")
                                .link()
                                .label("在设置中查看本地执行器")
                                .on_click(
                                    cx.listener(|view, _, _, cx| {
                                        view.show_view(View::Settings, cx)
                                    }),
                                ),
                        )
                    })
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .pt_2()
                            .child(
                                Button::new("dismiss-session-form")
                                    .ghost()
                                    .label("取消")
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.show_view(View::Command, cx)
                                    })),
                            )
                            .child(
                                Button::new("create-session")
                                    .primary()
                                    .label("创建会话")
                                    .disabled(runner.is_none())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.create_session(window, cx)
                                    })),
                            ),
                    ),
            ),
        )
    }

    fn form_runner(&self, form: &SessionForm) -> Option<&RunnerInfo> {
        let preferred = form.runner_id.as_deref().or_else(|| {
            self.state
                .workspaces
                .iter()
                .find(|workspace| workspace.id == form.workspace_id)?
                .default_runner
                .as_deref()
        });
        let mut available = self.state.runners.iter().filter(|runner| runner.available);
        available
            .clone()
            .find(|runner| Some(runner.id.as_str()) == preferred)
            .or_else(|| available.next())
    }

    fn create_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(runtime), Some(form)) = (&self.runtime, &self.session_form) else {
            return;
        };
        let Some(runner) = self.form_runner(form) else {
            return;
        };
        let model = form.model_for(runner);
        let count = self
            .state
            .sessions
            .iter()
            .filter(|row| row.session.workspace_id == form.workspace_id)
            .count();
        match runtime.create_session(
            &form.workspace_id,
            &runner.id,
            SessionOrigin::Local,
            format!("会话 {}", count + 1),
            model,
            None,
        ) {
            Ok(session) => {
                let id = session.id.clone();
                self.state.upsert_session(session);
                self.select_session(&id, window, cx);
            }
            Err(error) => {
                self.feedback = Some(format!("创建会话失败：{error}").into());
                cx.notify();
            }
        }
    }
}

fn choice<T: Clone + PartialEq + 'static>(
    label: &'static str,
    options: Vec<(T, SharedString)>,
    selected: Option<&T>,
    placeholder: &'static str,
    update: fn(&mut SessionForm, T),
    cx: &Context<TetherWindow>,
) -> Div {
    let selected = selected.cloned();
    let title = options
        .iter()
        .find(|(value, _)| selected.as_ref() == Some(value))
        .map_or_else(|| placeholder.into(), |(_, title)| title.clone());
    let view = cx.weak_entity();
    v_flex()
        .gap_1p5()
        .child(Label::new(label).id(label).text_sm().font_medium())
        .child(
            Button::new(label)
                .outline()
                .w_full()
                .accessibility_label(format!("{label}，{title}"))
                .disabled(options.is_empty())
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .gap_2()
                        .child(Label::new(title).min_w_0().truncate())
                        .child(Icon::new(AppIcon::ChevronDown).size(px(14.))),
                )
                .dropdown_menu(move |menu, _, _| {
                    options.iter().fold(
                        menu.min_w(px(180.)).scrollable(true),
                        |menu, (value, label)| {
                            let checked = selected.as_ref() == Some(value);
                            let value = value.clone();
                            let view = view.clone();
                            menu.item(
                                PopupMenuItem::new(label.clone())
                                    .when(checked, |item| item.icon(Icon::new(AppIcon::Check)))
                                    .on_click(move |_, _, cx| {
                                        let _ = view.update(cx, |view, cx| {
                                            if let Some(form) = &mut view.session_form {
                                                update(form, value.clone());
                                                cx.notify();
                                            }
                                        });
                                    }),
                            )
                        },
                    )
                }),
        )
}
