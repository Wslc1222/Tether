use super::settings::{PluginSettingsForm, SettingsInput};
use super::*;
use crate::{
    notifications::{NotificationPayload, NotificationTarget, PluginNotification},
    plugin_worker::AppCall,
    ui::View,
};
use gpui_kit::base::FocusTrapElement;
use serde::Deserialize;
use tether_plugins::{
    ui::SetPopoverParams, DialogSpec, PluginAppState, PluginMotionMode, PluginTheme,
    RightPanelRole, RpcError, SetModalParams, SetRightPanelParams, SettingKind,
};
use tokio::sync::oneshot;

pub(in crate::ui) struct Dialog {
    pub(super) plugin_id: String,
    spec: DialogSpec,
    pub(super) focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    error: Option<String>,
    pub(super) form: PluginSettingsForm,
    reply: Option<oneshot::Sender<Result<Value, RpcError>>>,
}

impl TetherWindow {
    fn plugin_layer_return_focus(&self, window: &Window, cx: &App) -> Option<FocusHandle> {
        let focused = window.focused(cx)?;
        if let Some(dialog) = self
            .plugins
            .exiting_dialog
            .as_ref()
            .filter(|dialog| dialog.focus == focused)
        {
            return dialog.return_focus.clone();
        }
        if let Some(modal) = self
            .plugins
            .exiting_modal
            .as_ref()
            .filter(|modal| modal.focus == focused)
        {
            return modal.return_focus.clone();
        }
        Some(focused)
    }

    pub(in crate::ui) fn plugin_layer_exit_owns_focus(&self, window: &Window) -> bool {
        self.plugins
            .exiting_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.focus.is_focused(window))
            || self
                .plugins
                .exiting_modal
                .as_ref()
                .is_some_and(|modal| modal.focus.is_focused(window))
    }

    pub(in crate::ui) fn plugin_app_state(&self, cx: &App) -> PluginAppState {
        let session = self.state.active().map(|row| &row.session);
        PluginAppState {
            theme: if cx.theme().mode.is_dark() {
                PluginTheme::Dark
            } else {
                PluginTheme::Light
            },
            active_view: Some(match &self.view {
                View::Plugin(id) => format!("plugin:{id}"),
                view => view.key().to_owned(),
            }),
            active_session_id: session.map(|s| s.id.clone()),
            active_workspace_id: session
                .map(|s| s.workspace_id.clone())
                .or_else(|| self.draft_workspace().map(|w| w.id.clone())),
        }
    }

    pub(super) fn handle_plugin_call(
        &mut self,
        call: AppCall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let AppCall {
            plugin,
            method,
            params,
            reply,
        } = call;
        let string = |key: &str| {
            params[key]
                .as_str()
                .ok_or_else(|| RpcError::invalid_params(format!("缺少字符串参数 {key}")))
        };
        if method == "ui.pick_path" {
            let picker = cx.prompt_for_paths(PathPromptOptions {
                files: params["files"].as_bool().unwrap_or(true),
                directories: params["directories"].as_bool().unwrap_or(false),
                multiple: params["multiple"].as_bool().unwrap_or(false),
                prompt: params["prompt"].as_str().map(Into::into),
            });
            cx.spawn(async move |_, _| {
                let result = picker
                    .await
                    .map_err(|e| RpcError::internal(e.to_string()))
                    .and_then(|r| r.map_err(|e| RpcError::internal(e.to_string())));
                let _ = reply.send(result.map(|paths| json!({"paths":paths.unwrap_or_default()})));
            })
            .detach();
            return;
        }
        if method == "ui.show_dialog" {
            if self.plugins.dialog.is_some() {
                let _ = reply.send(Err(RpcError::unavailable("已有插件表单打开")));
                return;
            }
            let spec = match serde_json::from_value(params.get("dialog").cloned().unwrap_or(params))
            {
                Ok(spec) => spec,
                Err(e) => {
                    let _ = reply.send(Err(RpcError::invalid_params(e.to_string())));
                    return;
                }
            };
            self.dismiss_plugin_popover(cx);
            let return_focus =
                if self.plugins.modal.is_some() && self.close_model_picker(window, cx, false) {
                    self.plugins.modal.as_ref().map(|modal| modal.focus.clone())
                } else {
                    self.plugin_layer_return_focus(window, cx)
                };
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            self.plugins.dialog = Some(Dialog {
                plugin_id: plugin,
                spec,
                focus,
                return_focus,
                error: None,
                form: Default::default(),
                reply: Some(reply),
            });
            self.set_overlay_open("plugin-dialog", true, cx);
            cx.notify();
            return;
        }
        if method == "app.open_in_terminal" {
            let path = params["path"].as_str().map(std::path::PathBuf::from);
            let Some(path) = path.filter(|p| p.is_absolute()) else {
                let _ = reply.send(Err(RpcError::invalid_params("需要绝对路径")));
                return;
            };
            let task = cx.background_spawn(async move {
                std::process::Command::new("/usr/bin/open")
                    .args(["-a", "Terminal"])
                    .arg(path)
                    .status()
            });
            cx.spawn(async move |_, _| {
                let result = task
                    .await
                    .map_err(|e| RpcError::internal(e.to_string()))
                    .and_then(|s| {
                        if s.success() {
                            Ok(json!({}))
                        } else {
                            Err(RpcError::internal("打开终端失败"))
                        }
                    });
                let _ = reply.send(result);
            })
            .detach();
            return;
        }
        let result = (|| {
            match method.as_str() {
                "app.get_state" => {
                    let mut state = json!(self.plugin_app_state(cx));
                    state["motion_mode"] =
                        json!(PluginMotionMode::from_reduced(cx.reduce_motion()));
                    state["reduce_motion"] = json!(cx.reduce_motion());
                    state["command_tabs"] = Value::Array(self.plugins.command_tabs.iter().map(|tab| json!({
                        "plugin_id": tab.plugin_id,
                        "title": tab.title,
                        "active": self.view == View::Command && self.plugins.active_command_tab.as_ref() == Some(&tab.plugin_id),
                    })).collect());
                    state["right_panel"] = json!({
                        "open": self.plugin_panel_visible(window),
                        "mode": self.effective_right_panel_mode(window),
                        "plugin_id": self.plugins.visible_panel_id(),
                    });
                    if self.plugins.inspector.is_some() {
                        state["right_panel"]["role"] = json!("inspector");
                    }
                    state["popover"] = json!(self.plugins.popover.as_ref().map(|popover| {
                        json!({
                            "plugin_id": popover.plugin_id,
                            "action_id": popover.action_id,
                            "mode": if popover.docked {"docked"} else {"overlay"},
                            "pinned": popover.docked,
                        })
                    }));
                    state["modal"] = json!(self.plugins.modal.as_ref().map(|modal| {
                        json!({"plugin_id": modal.plugin_id, "title": modal.title, "size": modal.size})
                    }));
                    return Ok(state);
                }
                "app.set_motion_mode" => {
                    #[derive(Deserialize)]
                    #[serde(deny_unknown_fields)]
                    struct Params {
                        mode: PluginMotionMode,
                    }
                    let params = Params::deserialize(&params)
                        .map_err(|error| RpcError::invalid_params(error.to_string()))?;
                    self.set_motion_mode(params.mode, cx);
                }
                "app.locate_active_session" => {
                    if !self.locate_active_session(cx) {
                        return Err(RpcError::unavailable("当前没有选中的会话"));
                    }
                }
                "app.navigate" => {
                    let target = string("view")?;
                    let view = match target {
                        "command" => View::Command,
                        "bot_web" | "brain_web" => View::BotWeb,
                        "plugins" => View::Plugins,
                        "settings" => {
                            use crate::ui::SettingsSection;
                            #[derive(Deserialize)]
                            struct Target {
                                section: Option<SettingsSection>,
                                plugin_id: Option<String>,
                            }
                            let target = Target::deserialize(&params)
                                .map_err(|error| RpcError::invalid_params(error.to_string()))?;
                            if let Some(id) = target.plugin_id {
                                self.plugins
                                    .cards
                                    .get(&id)
                                    .filter(|card| {
                                        !card.snapshot.manifest.settings.is_empty()
                                            || (card.running()
                                                && card
                                                    .snapshot
                                                    .views
                                                    .contains_key(&PluginSlot::SettingsSection))
                                    })
                                    .ok_or_else(|| RpcError::not_found("未找到目标插件设置"))?;
                                self.select_settings_section(SettingsSection::Plugins, cx);
                                self.settings_plugin_target = Some(id);
                            } else if let Some(section) = target.section {
                                self.select_settings_section(section, cx);
                            }
                            View::Settings
                        }
                        id => {
                            let id = if id == "plugin" {
                                params["plugin_id"].as_str().unwrap_or(&plugin)
                            } else {
                                id.strip_prefix("plugin:").unwrap_or(id)
                            };
                            self.plugins
                                .cards
                                .get(id)
                                .filter(|c| {
                                    c.snapshot.enabled
                                        && c.snapshot.manifest.slots.contains(&PluginSlot::MainView)
                                })
                                .ok_or_else(|| RpcError::not_found("未找到目标视图"))?;
                            View::Plugin(id.into())
                        }
                    };
                    if view == View::Command {
                        if let Some(id) = params["session_id"].as_str() {
                            self.select_session(id, window, cx);
                        }
                    }
                    self.show_view(view, window, cx);
                }
                "app.compose_draft" => {
                    let text = string("text")?;
                    let append = match params["mode"].as_str().unwrap_or("replace") {
                        "replace" => false,
                        "append" => true,
                        _ => return Err(RpcError::invalid_params("无效草稿模式")),
                    };
                    self.plugins.select_session_tab();
                    self.show_view(View::Command, window, cx);
                    let id = self
                        .composer_id()
                        .ok_or_else(|| RpcError::unavailable("当前没有可用的输入框"))?
                        .to_owned();
                    let input = self.draft(&id, window, cx);
                    input.update(cx, |state, cx| {
                        let value = if append {
                            format!("{}{text}", state.value())
                        } else {
                            text.into()
                        };
                        state.set_value(value, window, cx);
                    });
                    if params["submit"].as_bool() == Some(true) {
                        self.submit_prompt(window, cx);
                    }
                }
                "app.toast" => {
                    let kind = match params["tone"].as_str() {
                        Some("success") => ToastKind::Success,
                        Some("warning" | "danger" | "error") => ToastKind::Warning,
                        _ => ToastKind::Info,
                    };
                    self.toast(kind, string("message")?.to_owned(), cx);
                }
                "app.notify" => {
                    if !self.notifications.enabled() {
                        return Err(RpcError::unavailable("系统提醒已停用"));
                    }
                    self.notifications.send(NotificationPayload {
                        title: string("title")?.into(),
                        subtitle: params["subtitle"].as_str().map(str::to_owned),
                        body: params["body"].as_str().unwrap_or_default().into(),
                        target: match params["action_id"]
                            .as_str()
                            .filter(|action| !action.trim().is_empty())
                        {
                            None => NotificationTarget::None,
                            Some(action) => NotificationTarget::Plugin(PluginNotification {
                                plugin_id: plugin.clone(),
                                action_id: action.into(),
                                payload: params["payload"].clone(),
                                fallback_session_id: None,
                            }),
                        },
                    });
                }
                "app.dismiss_popover" | "ui.set_popover" => {
                    if method == "ui.set_popover" {
                        // 共享协议路由已校验动作归属并填入缺省动作。
                        let SetPopoverParams { open, action_id } =
                            SetPopoverParams::deserialize(&params)
                                .map_err(|error| RpcError::invalid_params(error.to_string()))?;
                        if open {
                            let action_id = action_id
                                .ok_or_else(|| RpcError::invalid_params("缺少浮卡动作"))?;
                            if !self.open_plugin_popover(&plugin, &action_id, window, cx) {
                                return Err(RpcError::unavailable("插件浮卡在当前视图不可用"));
                            }
                            return Ok(json!({}));
                        }
                    }
                    if self
                        .plugins
                        .popover
                        .as_ref()
                        .is_some_and(|popover| popover.plugin_id == plugin)
                    {
                        self.dismiss_plugin_popover(cx);
                    }
                }
                "ui.set_command_tab" => {
                    let Some(card) = self.plugins.cards.get(&plugin).filter(|card| {
                        card.snapshot
                            .manifest
                            .slots
                            .contains(&PluginSlot::CommandTab)
                    }) else {
                        return Err(RpcError::new("forbidden", "插件未声明 command_tab 槽位"));
                    };
                    if !params.is_object() {
                        return Err(RpcError::invalid_params("指挥台标签参数必须为对象"));
                    }
                    let params = tether_plugins::SetCommandTabParams::deserialize(&params)
                        .map_err(|error| RpcError::invalid_params(error.to_string()))?;
                    if params.open {
                        let mut tab = CommandTab {
                            return_view: None,
                            plugin_id: plugin.clone(),
                            title: params
                                .title
                                .unwrap_or_else(|| card.snapshot.manifest.name.clone()),
                            icon: params
                                .icon
                                .as_deref()
                                .or(card.snapshot.manifest.icon.as_deref())
                                .and_then(plugin_icon),
                            badge: params.badge,
                            badge_tone: params.badge_tone,
                        };
                        if let Some(old) = self
                            .plugins
                            .command_tabs
                            .iter_mut()
                            .find(|item| item.plugin_id == plugin)
                        {
                            if params.focus == Some(false) {
                                tab.return_view = old.return_view.take();
                            }
                            *old = tab;
                        } else {
                            self.plugins.command_tabs.push(tab);
                        }
                        if params.focus.unwrap_or(true) {
                            self.activate_command_tab(Some(&plugin), window, cx);
                        }
                        cx.notify();
                    } else {
                        self.close_command_tab(&plugin, window, cx);
                    }
                }
                "ui.set_right_panel" => {
                    if !params.is_object() {
                        return Err(RpcError::invalid_params("右侧面板参数必须为对象"));
                    }
                    let SetRightPanelParams { open, role, .. } =
                        SetRightPanelParams::deserialize(&params)
                            .map_err(|error| RpcError::invalid_params(error.to_string()))?;
                    let owns_inspector = self.plugins.inspector.as_ref() == Some(&plugin);
                    if open
                        && (!self.plugins.right_panel_available(&plugin)
                            || self.view == View::BotWeb)
                    {
                        return Err(RpcError::unavailable("插件右栏在当前视图不可用"));
                    }
                    if open {
                        if let Some(destination) = self.take_tab_return_view(&plugin) {
                            self.plugins.active_command_tab = None;
                            self.change_view(destination, window, cx);
                        }
                    }
                    let inspector = if open {
                        role == Some(RightPanelRole::Inspector)
                            || matches!(&self.view,View::Plugin(id) if id != &plugin)
                    } else {
                        role.map_or(owns_inspector, |role| role == RightPanelRole::Inspector)
                    };
                    if open && inspector {
                        self.open_inspector(plugin, cx);
                    } else if inspector {
                        if owns_inspector {
                            self.dismiss_visible_panel(cx);
                        }
                    } else if open {
                        if !self.plugins.right_panel_allowed(&plugin, &self.view) {
                            return Err(RpcError::unavailable("插件右侧面板在当前视图不可用"));
                        }
                        if owns_inspector || self.persistent_panel_owner() == Some(plugin.as_str())
                        {
                            self.plugins.inspector = None;
                        }
                        self.plugins.panel_plugin = Some(plugin);
                        self.set_plugin_panel_open(true, cx);
                    } else if self
                        .plugins
                        .panel_plugin
                        .as_ref()
                        .is_none_or(|id| id == &plugin)
                    {
                        self.set_plugin_panel_open(false, cx);
                    }
                }
                "ui.set_modal" => {
                    let SetModalParams { open, title, size } = SetModalParams::deserialize(&params)
                        .map_err(|error| RpcError::invalid_params(error.to_string()))?;
                    if open {
                        let card = self
                            .plugins
                            .cards
                            .get(&plugin)
                            .filter(|card| card.snapshot.enabled)
                            .ok_or_else(|| RpcError::unavailable("插件未启用"))?;
                        let manifest = &card.snapshot.manifest;
                        if !manifest.slots.contains(&PluginSlot::Modal) {
                            return Err(RpcError::new("forbidden", "插件未声明 modal 槽位"));
                        }
                        let title = title
                            .filter(|title| !title.trim().is_empty())
                            .unwrap_or_else(|| manifest.name.clone());
                        let size = size.unwrap_or_default();
                        let restart_count = card.snapshot.restart_count;
                        self.dismiss_plugin_popover(cx);
                        if let Some(modal) = self.plugins.modal.as_mut().filter(|modal| {
                            modal.plugin_id == plugin && modal.restart_count == restart_count
                        }) {
                            modal.title = title;
                            modal.size = size;
                        } else {
                            self.close_plugin_modal(window, cx);
                            let return_focus = self.plugin_layer_return_focus(window, cx);
                            self.close_model_picker(window, cx, false);
                            let focus = cx.focus_handle();
                            let return_focus = if let Some(dialog) = self.plugins.dialog.as_mut() {
                                dialog.return_focus.replace(focus.clone())
                            } else {
                                focus.focus(window, cx);
                                return_focus
                            };
                            self.plugins.modal = Some(PluginModal {
                                plugin_id: plugin,
                                title,
                                size,
                                restart_count,
                                focus,
                                return_focus,
                            });
                            self.set_overlay_open("plugin-modal", true, cx);
                        }
                        cx.notify();
                    } else if self
                        .plugins
                        .modal
                        .as_ref()
                        .is_some_and(|modal| modal.plugin_id == plugin)
                    {
                        self.close_plugin_modal(window, cx);
                    }
                }
                "app.clipboard_read" => {
                    return Ok(json!({"text":cx.read_from_clipboard().and_then(|item|item.text())}))
                }
                "app.clipboard_write" => {
                    cx.write_to_clipboard(ClipboardItem::new_string(string("text")?.to_owned()))
                }
                "app.open_url" => cx.open_url(plugin_open_url(string("url")?)?.as_str()),
                #[cfg(target_os = "macos")]
                "webview.grant_file_url" => {
                    return self
                        .plugin_webview
                        .borrow_mut()
                        .grant_file(&plugin, std::path::Path::new(string("path")?));
                }
                #[cfg(target_os = "macos")]
                "webview.revoke_file_url" => {
                    self.plugin_webview
                        .borrow_mut()
                        .revoke_files(&plugin, params["url"].as_str());
                    return Ok(json!({"ok":true}));
                }
                #[cfg(target_os = "macos")]
                "app.quick_look" => {
                    let native = crate::webview::gpui_native_view(window)
                        .and_then(|view| view.window())
                        .ok_or_else(|| RpcError::unavailable("未找到 AppKit 窗口"))?;
                    crate::quick_look::QuickLook::show(
                        &mut self.quick_look,
                        native,
                        std::path::Path::new(string("path")?),
                    )?;
                    return Ok(json!({"ok":true}));
                }
                #[cfg(not(target_os = "macos"))]
                "app.quick_look" | "webview.grant_file_url" | "webview.revoke_file_url" => {
                    return Err(RpcError::unavailable("当前系统不支持原生文件预览"));
                }
                "app.open_path" => cx.open_with_system(std::path::Path::new(string("path")?)),
                "app.reveal_in_finder" => cx.reveal_path(std::path::Path::new(string("path")?)),
                _ => return Err(RpcError::not_found(method)),
            }
            Ok(json!({}))
        })();
        let _ = reply.send(result);
    }

    pub(in crate::ui) fn close_plugin_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut modal) = self.plugins.modal.take() else {
            return false;
        };
        self.close_model_picker(window, cx, false);
        if let Some(dialog) = self.plugins.dialog.as_mut() {
            dialog.return_focus = modal.return_focus.take();
        } else if let Some(dialog) = self
            .plugins
            .exiting_dialog
            .as_mut()
            .filter(|dialog| dialog.focus.is_focused(window))
        {
            dialog.return_focus = modal.return_focus.take();
        } else if cx.reduce_motion() {
            restore_focus(modal.return_focus.take(), window, cx);
        } else {
            modal.focus.focus(window, cx);
        }
        if cx.reduce_motion() {
            self.set_overlay_open("plugin-modal", false, cx);
        } else {
            self.plugins.exiting_modal = Some(modal);
        }
        cx.notify();
        true
    }

    pub(in crate::ui) fn dismiss_plugin_overlay_on_escape(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.plugins.dialog.is_some() {
            return false;
        }
        if let Some(modal) = self.plugins.modal.as_ref() {
            return !self.plugin_slot_menu_open(PluginSlot::Modal, &modal.plugin_id)
                && self.close_plugin_modal(window, cx);
        }
        (self.plugins.popover.as_ref().is_some_and(|popover| {
            !popover.docked && !self.plugin_slot_menu_open(PluginSlot::Popover, &popover.plugin_id)
        }) && self.dismiss_plugin_popover(cx))
            || (self.open_overlays.contains("plugin-right-panel")
                && !self.right_panel_menu_open()
                && self.dismiss_visible_panel(cx))
    }

    pub(in crate::ui) fn finish_plugin_dialog(
        &mut self,
        submitted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(dialog) = self.plugins.dialog.as_mut() else {
            return false;
        };
        let mut values = serde_json::Map::new();
        if submitted {
            for field in &dialog.spec.fields {
                let value = match dialog.form.inputs.get(&field.key) {
                    Some((_, input)) => {
                        let text = match input {
                            SettingsInput::Line(s) => s.read(cx).value(),
                            SettingsInput::Multiline(s) => s.read(cx).value(),
                        };
                        if field.kind == SettingKind::Number && !text.is_empty() {
                            let Some(number) =
                                text.parse().ok().and_then(serde_json::Number::from_f64)
                            else {
                                dialog.error = Some(format!("请填写有效的{}", field.label));
                                cx.notify();
                                return true;
                            };
                            Value::Number(number)
                        } else {
                            Value::String(text.to_string())
                        }
                    }
                    None => dialog
                        .form
                        .choices
                        .get(&field.key)
                        .or(field.default.as_ref())
                        .cloned()
                        .unwrap_or(if field.kind == SettingKind::Boolean {
                            Value::Bool(false)
                        } else {
                            Value::Null
                        }),
                };
                if field.required
                    && (value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty()))
                {
                    dialog.error = Some(format!("请填写{}", field.label));
                    cx.notify();
                    return true;
                }
                values.insert(field.key.clone(), value);
            }
        }
        let mut dialog = self.plugins.dialog.take().unwrap();
        if let Some(reply) = dialog.reply.take() {
            let _ = reply.send(Ok(json!({"submitted":submitted,"values":values})));
        }
        if cx.reduce_motion() {
            restore_focus(dialog.return_focus.take(), window, cx);
            self.set_overlay_open("plugin-dialog", false, cx);
        } else {
            dialog.focus.focus(window, cx);
            self.plugins.exiting_dialog = Some(dialog);
        }
        cx.notify();
        true
    }

    pub(in crate::ui) fn plugin_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let live = self.plugins.dialog.is_some();
        let sample = motion::presence(
            "plugin-dialog-layer",
            live,
            cx.theme().motion_tokens().duration_normal,
            window,
            cx,
        );
        if !sample.should_render() {
            if let Some(dialog) = self
                .plugins
                .exiting_dialog
                .take()
                .filter(|dialog| dialog.focus.is_focused(window))
            {
                restore_focus(dialog.return_focus, window, cx);
            }
            self.set_overlay_open("plugin-dialog", false, cx);
            return None;
        }
        if live {
            self.plugins.exiting_dialog = None;
        }
        let dialog = self
            .plugins
            .dialog
            .as_mut()
            .or(self.plugins.exiting_dialog.as_mut())?;
        let progress = sample.progress;
        let palette = Palette::current(cx);
        let fields = dialog
            .spec
            .fields
            .iter()
            .map(|field| {
                let opts =
                    super::settings::field_options(field, &self.state, self.bridge.manager());
                dialog
                    .form
                    .field(None, field, field.default.as_ref(), opts, window, cx)
            })
            .collect::<Vec<_>>();
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().opacity(0.35 * progress))
                .child(
                    motion::moving_surface(
                        v_flex()
                            .id("plugin-dialog")
                            .debug_selector(|| "plugin-dialog".into())
                            .w(px(420.))
                            .max_w_full()
                            .max_h_full()
                            .p_5()
                            .gap_3()
                            .rounded(RADIUS_DIALOG)
                            .relative()
                            .top(px(12. * (1. - progress)))
                            .bg(palette.surface_bg)
                            .child(Label::new(dialog.spec.title.clone()).font_semibold())
                            .children(dialog.spec.description.clone().map(Label::new))
                            .children(
                                dialog
                                    .error
                                    .clone()
                                    .map(|e| Label::new(e).text_sm().text_color(cx.theme().danger)),
                            )
                            .child(
                                v_flex()
                                    .id("dialog-fields")
                                    .min_h_0()
                                    .gap_2()
                                    .overflow_y_scroll()
                                    .children(fields),
                            )
                            .child(
                                h_flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        Button::new("cancel")
                                            .debug_selector(|| "plugin-dialog-cancel".into())
                                            .label(
                                                dialog
                                                    .spec
                                                    .cancel_label
                                                    .clone()
                                                    .unwrap_or_else(|| "取消".into()),
                                            )
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                view.finish_plugin_dialog(false, window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("submit")
                                            .debug_selector(|| "plugin-dialog-submit".into())
                                            .primary()
                                            .label(
                                                dialog
                                                    .spec
                                                    .submit_label
                                                    .clone()
                                                    .unwrap_or_else(|| "确定".into()),
                                            )
                                            .on_click(cx.listener(|view, _, window, cx| {
                                                view.finish_plugin_dialog(true, window, cx);
                                            })),
                                    ),
                            ),
                        progress,
                    )
                    .map(|layer| {
                        if live {
                            layer
                                .focus_trap("plugin-dialog-focus", &dialog.focus)
                                .into_any_element()
                        } else {
                            layer
                                .track_focus(&dialog.focus)
                                .child(div().absolute().inset_0().occlude())
                                .into_any_element()
                        }
                    }),
                ),
        )
    }
}

pub(super) fn restore_focus(focus: Option<FocusHandle>, window: &mut Window, cx: &mut App) {
    if let Some(focus) = focus {
        #[cfg(target_os = "macos")]
        crate::webview::ensure_gpui_first_responder(window);
        focus.focus(window, cx);
    } else {
        window.blur(cx);
    }
}

fn plugin_open_url(raw: &str) -> Result<url::Url, RpcError> {
    url::Url::parse(raw)
        .ok()
        .filter(|url| {
            matches!(
                url.scheme(),
                "http" | "https" | "mailto" | "x-apple.systempreferences"
            )
        })
        .ok_or_else(|| RpcError::invalid_params("仅支持 HTTP、HTTPS、邮件和系统设置链接"))
}

#[cfg(test)]
mod tests {
    use super::plugin_open_url;

    #[test]
    fn open_url_requires_an_allowed_absolute_url() {
        for url in [
            "http://example.invalid/",
            "HTTPS://example.invalid/",
            "mailto:test@example.invalid",
            "x-apple.systempreferences:com.apple.preference.notifications",
        ] {
            assert!(plugin_open_url(url).is_ok(), "{url}");
        }
        for url in [
            "",
            "relative/path",
            "https://",
            "file:///tmp/example",
            "javascript:void(0)",
            "data:text/plain,example",
            "tether-plugin://example/index.html",
            "x-test:example",
        ] {
            assert_eq!(
                plugin_open_url(url).unwrap_err().code,
                "invalid_params",
                "{url}"
            );
        }
    }
}
