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

pub(super) enum SurfaceCommand {
    Set(tether_plugins::SetSurfaceParams),
    RestoreInspector(String),
    Card(SetPopoverParams),
    Panel(SetRightPanelParams),
    Tab(tether_plugins::SetCommandTabParams),
}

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

    pub(in crate::ui) fn handle_plugin_call(
        &mut self,
        call: AppCall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let AppCall {
            scope,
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
            self.close_system_popover(cx);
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
        #[cfg(target_os = "macos")]
        let navigation = matches!(
            method.as_str(),
            "ui.set_surface"
                | "ui.set_popover"
                | "ui.set_right_panel"
                | "ui.set_command_tab"
                | "app.navigate"
        );
        #[cfg(target_os = "macos")]
        if navigation && self.plugins.flushing {
            let _ = reply.send(Err(RpcError::unavailable("正在同步编辑草稿")));
            return;
        }
        let result = (|| {
            if scope.as_ref().is_some_and(|s| s.strong_count() == 0) {
                return Err(RpcError::new("forbidden", "视图授权已失效"));
            }
            match method.as_str() {
                "app.get_state" => {
                    let mut state = json!(self.plugin_app_state(cx));
                    state["motion_mode"] =
                        json!(PluginMotionMode::from_reduced(cx.reduce_motion()));
                    state["reduce_motion"] = json!(cx.reduce_motion());
                    state["command_tabs"] = Value::Array(self.plugins.tabs(&self.view).items.iter().map(|tab| json!({
                        "plugin_id": tab.plugin_id,
                        "title": tab.title,
                        "active": self.plugins.tabs(&self.view).active.as_ref() == Some(&tab.plugin_id),
                    })).collect());
                    state["right_panel"] = json!({
                        "open": self.plugin_panel_visible(window),
                        "mode": self.effective_right_panel_mode(window),
                        "plugin_id": self.plugins.visible_panel_id(),
                    });
                    if self.plugins.right.inspector.is_some() {
                        state["right_panel"]["role"] = json!("inspector");
                    }
                    state["right_surface"] = json!(self.right_surface().map(|s| json!({
                        "plugin_id":s.plugin_id,"entry_id":s.entry_id,"mode":s.mode,"visible":true
                    })));
                    state["popover"] = json!(self
                        .plugins
                        .right
                        .system_popover
                        .as_ref()
                        .or(self.plugins.right.popover.as_ref())
                        .map(|popover| {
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
                "app.get_update_state" | "app.check_for_updates" => {
                    if !params.as_object().is_some_and(|m| m.is_empty()) {
                        return Err(RpcError::invalid_params("需要空对象"));
                    }
                    if method == "app.check_for_updates" && !self.start_update(false, cx) {
                        return Err(RpcError::unavailable("已有更新任务正在进行"));
                    }
                    return Ok(self.updater.snapshot());
                }
                "app.set_auto_check_updates" => {
                    let enabled = params
                        .as_object()
                        .filter(|m| m.len() == 1)
                        .and_then(|m| m.get("enabled"))
                        .and_then(Value::as_bool)
                        .ok_or_else(|| RpcError::invalid_params("需要布尔字段 enabled"))?;
                    self.set_auto_check(enabled, cx)
                        .map_err(|e| RpcError::unavailable(e.message()))?;
                    return Ok(self.updater.snapshot());
                }
                "app.get_appearance" => {
                    if !params.as_object().is_some_and(|map| map.is_empty()) {
                        return Err(RpcError::invalid_params("需要空对象"));
                    }
                    return Ok(json!(Palette::current(cx).appearance()));
                }
                "app.set_reading_width" => {
                    let mode = params
                        .as_object()
                        .filter(|map| map.len() == 1)
                        .and_then(|map| map.get("mode"))
                        .ok_or_else(|| RpcError::invalid_params("需要 mode 字段"))?;
                    let mode = tether_plugins::ReadingWidth::deserialize(mode)
                        .map_err(|error| RpcError::invalid_params(error.to_string()))?;
                    crate::ui::palette::set_reading_width(mode, cx);
                }
                "app.set_theme" => {
                    #[derive(Deserialize)]
                    #[serde(deny_unknown_fields)]
                    struct Params {
                        mode: tether_plugins::ThemePreference,
                    }
                    if !params.is_object() {
                        return Err(RpcError::invalid_params("需要 mode 字段"));
                    }
                    let params = Params::deserialize(&params)
                        .map_err(|error| RpcError::invalid_params(error.to_string()))?;
                    crate::ui::palette::set_theme(params.mode, window, cx);
                }
                "app.set_accent" => {
                    use crate::ui::palette::{parse_hex, DEFAULT_ACCENT};
                    let Some(map) = params.as_object().filter(|map| map.len() == 1) else {
                        return Err(RpcError::invalid_params("需要 hex 字段"));
                    };
                    let hex = match map.get("hex") {
                        Some(Value::Null) => DEFAULT_ACCENT,
                        Some(Value::String(hex)) => parse_hex(hex)
                            .ok_or_else(|| RpcError::invalid_params("需要 #RRGGBB"))?,
                        _ => return Err(RpcError::invalid_params("需要 hex 字符串或 null")),
                    };
                    self.set_accent(hex, window, cx);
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
                    let title = string("title")?;
                    let suppress = match params.get("suppress_when_view_active") {
                        None => false,
                        Some(Value::Bool(value)) => *value,
                        Some(_) => {
                            return Err(RpcError::invalid_params(
                                "suppress_when_view_active 须为布尔值",
                            ))
                        }
                    };
                    if !self.notifications.enabled() {
                        return Err(RpcError::unavailable("系统提醒已停用"));
                    }
                    if suppress
                        && window.is_window_active()
                        && self.view == View::Plugin(plugin.clone())
                    {
                        return Ok(json!({}));
                    }
                    self.notifications.send(NotificationPayload {
                        title: title.into(),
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
                "app.dismiss_popover"
                | "ui.set_popover"
                | "ui.set_surface"
                | "ui.set_command_tab"
                | "ui.set_right_panel" => {
                    if !params.is_object() {
                        return Err(RpcError::invalid_params("形态参数必须为对象"));
                    }
                    let invalid = |e: serde_json::Error| RpcError::invalid_params(e.to_string());
                    let command = match method.as_str() {
                        "ui.set_surface" => SurfaceCommand::Set(
                            tether_plugins::SetSurfaceParams::deserialize(&params)
                                .map_err(invalid)?,
                        ),
                        "ui.set_command_tab" => SurfaceCommand::Tab(
                            tether_plugins::SetCommandTabParams::deserialize(&params)
                                .map_err(invalid)?,
                        ),
                        "ui.set_right_panel" => SurfaceCommand::Panel(
                            SetRightPanelParams::deserialize(&params).map_err(invalid)?,
                        ),
                        "ui.set_popover" => SurfaceCommand::Card(
                            SetPopoverParams::deserialize(&params).map_err(invalid)?,
                        ),
                        _ => SurfaceCommand::Card(SetPopoverParams {
                            open: false,
                            action_id: None,
                        }),
                    };
                    self.apply_surface(&plugin, command, window, cx)?;
                }
                "ui.set_modal" => {
                    let SetModalParams { open, title, size } = SetModalParams::deserialize(&params)
                        .map_err(|error| RpcError::invalid_params(error.to_string()))?;
                    if open {
                        self.open_plugin_modal(
                            plugin,
                            title,
                            size.unwrap_or_default(),
                            window,
                            cx,
                        )?;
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
                "webview.grant_html_preview" => {
                    return self.plugin_webview.borrow_mut().grant_html(
                        &plugin,
                        std::path::Path::new(string("path")?),
                        params["draft_content"].as_str(),
                        params["workspace"] == true,
                        scope,
                    );
                }
                #[cfg(target_os = "macos")]
                "webview.grant_file_url" => {
                    return self.plugin_webview.borrow_mut().grant_scoped_file(
                        &plugin,
                        std::path::Path::new(string("path")?),
                        scope,
                    );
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
                "app.quick_look"
                | "webview.grant_html_preview"
                | "webview.grant_file_url"
                | "webview.revoke_file_url" => {
                    return Err(RpcError::unavailable("当前系统不支持原生文件预览"));
                }
                "app.open_path" => cx.open_with_system(std::path::Path::new(string("path")?)),
                "app.reveal_in_finder" => cx.reveal_path(std::path::Path::new(string("path")?)),
                _ => return Err(RpcError::not_found(method)),
            }
            Ok(json!({}))
        })();
        #[cfg(target_os = "macos")]
        if navigation && result.is_ok() {
            self.sync_plugin_webview(window, cx);
            if self.plugins.flushing {
                self.plugins.flush_reply = Some(reply);
                return;
            }
        }
        let _ = reply.send(result);
    }

    pub(super) fn apply_surface(
        &mut self,
        plugin: &str,
        command: SurfaceCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), RpcError> {
        use tether_plugins::{
            SetSurfaceParams,
            SurfaceMode::{Card, Panel, Tab},
        };
        #[cfg(target_os = "macos")]
        if self.plugins.flushing {
            return Err(RpcError::unavailable("正在同步编辑草稿"));
        }
        let card = self
            .plugins
            .cards
            .get(plugin)
            .ok_or_else(|| RpcError::unavailable("插件不可用"))?;
        let manifest = &card.snapshot.manifest;
        let progressive = matches!(command, SurfaceCommand::Set(_));
        let active_tab = self.plugins.tabs(&self.view).active.as_deref() == Some(plugin);
        let return_view = self
            .plugins
            .tabs(&self.view)
            .items
            .iter()
            .find(|tab| tab.plugin_id == plugin)
            .filter(|_| active_tab)
            .and_then(|t| t.return_view.as_ref());
        let mut role = None;
        let mut tab = None;
        let mut request = match command {
            SurfaceCommand::Set(request) => request,
            SurfaceCommand::RestoreInspector(entry) => {
                role = Some(RightPanelRole::Inspector);
                SetSurfaceParams {
                    open: true,
                    mode: Some(Panel),
                    entry_id: Some(entry),
                }
            }
            SurfaceCommand::Tab(p) => {
                if !manifest.slots.contains(&PluginSlot::CommandTab) {
                    return Err(RpcError::new("forbidden", "插件未声明 command_tab 槽位"));
                }
                let open = p.open;
                tab = Some(p);
                SetSurfaceParams {
                    open,
                    mode: Some(Tab),
                    entry_id: None,
                }
            }
            SurfaceCommand::Panel(p) => {
                role = p.role;
                SetSurfaceParams {
                    open: p.open,
                    mode: Some(Panel),
                    entry_id: None,
                }
            }
            SurfaceCommand::Card(p) => SetSurfaceParams {
                open: p.open,
                mode: Some(Card),
                entry_id: p.action_id,
            },
        };
        // 从来源视图升格的前台标签已绑定入口。两个收回接口都可以沿用它，
        // 即使同一插件还有其他支持 Panel 的入口，也不会选到其他面板。
        if request.open && request.mode == Some(Panel) && request.entry_id.is_none() && active_tab {
            request.entry_id = self.plugins.tabs(&self.view).entries.get(plugin).cloned();
        }
        let entry =
            if progressive
                || request.entry_id.is_some()
                || (request.open && manifest.entries.header_actions.iter().any(|a| a.explicit()))
            {
                Some(manifest.resolve_surface_in_slot(
                    &request,
                    tab.as_ref().map(|_| PluginSlot::CommandTab),
                )?)
            } else if request.open && request.mode == Some(Card) {
                manifest
                    .entries
                    .header_actions
                    .iter()
                    .find(|a| a.mode == tether_plugins::HeaderActionMode::Popover)
            } else {
                None
            };
        let system =
            entry.is_some_and(|a| a.placement == tether_plugins::HeaderActionPlacement::System);
        let selected = if system {
            self.plugins
                .right
                .system_popover
                .as_ref()
                .map(|p| SurfaceSelection {
                    plugin_id: p.plugin_id.clone(),
                    entry_id: Some(p.action_id.clone()),
                    mode: Card,
                })
        } else {
            self.right_surface()
        };
        let previous = selected.as_ref().filter(|s| s.plugin_id == plugin);
        if let Some(entry) = entry {
            request.entry_id = Some(entry.id.clone());
            if request.mode.is_none() {
                let modes = entry.surface_modes(&manifest.slots);
                let preferred = self
                    .plugins
                    .right
                    .views
                    .get(&self.view)
                    .filter(|s| {
                        s.last_entry
                            .as_ref()
                            .is_some_and(|(id, key)| id == plugin && key == &entry.id)
                    })
                    .map(|s| s.preferred_mode);
                request.mode = previous
                    .filter(|s| s.entry_id == request.entry_id)
                    .map(|s| s.mode)
                    .or(preferred)
                    .filter(|mode| modes.contains(mode))
                    .or_else(|| modes.first().copied());
            }
        }
        let mode = request
            .mode
            .ok_or_else(|| RpcError::invalid_params("缺少形态"))?;
        let slot = entry.map_or(mode.slot(), |a| a.surface_slot(mode));
        if !manifest.slots.contains(&slot) {
            return Err(if mode == Panel {
                RpcError::unavailable("插件未声明 right_panel 槽位")
            } else {
                RpcError::new("forbidden", "插件未声明对应槽位")
            });
        }
        let same = if slot == PluginSlot::CommandTab && active_tab {
            self.plugins.tabs(&self.view).entries.get(plugin) == request.entry_id.as_ref()
        } else {
            previous.is_some_and(|s| s.mode == mode && s.entry_id == request.entry_id)
        };
        if progressive && (!request.open && !same) {
            return Ok(());
        }
        if request.open {
            let origin = if system {
                &self.view
            } else {
                return_view.unwrap_or(&self.view)
            };
            if entry.is_some_and(|action| !self.action_allowed_in(card, action, origin)) {
                return Err(RpcError::unavailable("当前视图不接纳该入口"));
            }
            if progressive && same {
                return Ok(());
            }
            if mode == Panel
                && (!self.plugins.right_panel_available(plugin) || self.view == View::BotWeb)
            {
                return Err(RpcError::unavailable("插件右栏在当前视图不可用"));
            }
        }
        if slot == PluginSlot::Modal {
            if !request.open {
                self.close_plugin_modal(window, cx);
                return Ok(());
            }
            let entry = request.entry_id.expect("升格弹窗已解析入口");
            let from = previous
                .filter(|s| s.entry_id.as_ref() == Some(&entry) && matches!(s.mode, Card | Panel))
                .map(|s| s.mode);
            let source = crate::ui::PromotedModal {
                entry,
                from,
                inspector: self.plugins.right.inspector.is_some(),
                view: self.view.clone(),
                scan: self.plugins.scan,
            };
            self.open_plugin_modal(plugin.into(), None, ModalSize::Full, window, cx)?;
            if from == Some(Panel) {
                self.dismiss_visible_panel(cx);
                self.plugins.exiting_panel = None;
            }
            self.promoted_modal = Some(source);
            return Ok(());
        }
        let target = if (progressive
            || tab
                .as_ref()
                .is_some_and(|p| p.target_view == Some(tether_plugins::TabTargetView::Current)))
            && self.plugins.accepts_tabs(&self.view)
        {
            self.view.clone()
        } else {
            View::Command
        };
        let title = entry
            .filter(|_| tab.is_none())
            .map(|a| a.label.clone())
            .unwrap_or_else(|| manifest.name.clone());
        let icon = entry
            .filter(|_| tab.is_none())
            .map(|a| Some(a.icon.clone()))
            .unwrap_or_else(|| manifest.icon.clone());
        let entry_id = request.entry_id;
        let leaving_panel = request.open
            && !system
            && previous.is_some_and(|s| {
                s.mode == Panel
                    && s.entry_id.is_some()
                    && s.entry_id == entry_id
                    && matches!(mode, Card | Tab)
            });
        let migrate = !system && (progressive || entry.is_some_and(|e| e.explicit()));
        if request.open && migrate && self.promoted_modal.is_some() {
            self.promoted_modal = None;
            self.close_plugin_modal(window, cx);
        }
        if request.open && mode != Tab && !system && (mode == Panel || migrate) {
            if let Some(destination) = self.take_tab_return_view(plugin) {
                self.plugins.tabs_mut(&self.view).active = None;
                if migrate {
                    self.plugins.tabs_mut(&self.view).entries.remove(plugin);
                    self.plugins
                        .tabs_mut(&self.view)
                        .items
                        .retain(|tab| tab.plugin_id != plugin);
                }
                self.change_view(destination, window, cx);
            } else if migrate && self.plugins.tabs(&self.view).active.as_deref() == Some(plugin) {
                if matches!(self.view, View::Plugin(_)) {
                    let tabs = self.plugins.tabs_mut(&self.view);
                    tabs.items.retain(|t| t.plugin_id != plugin);
                    tabs.entries.remove(plugin);
                }
                if mode == Card && active_tab {
                    self.activate_command_tab(None, window, cx);
                } else {
                    self.plugins.tabs_mut(&self.view).active = None;
                }
            }
        }
        match mode {
            Card if request.open => {
                let action = entry_id.ok_or_else(|| RpcError::invalid_params("缺少浮卡动作"))?;
                if !self.open_plugin_popover(plugin, &action, window, cx) {
                    return Err(RpcError::unavailable("插件浮卡在当前视图不可用"));
                }
            }
            Card => {
                let matches = |p: &PluginPopoverState| {
                    p.plugin_id == plugin && entry_id.as_ref().is_none_or(|id| id == &p.action_id)
                };
                if self
                    .plugins
                    .right
                    .system_popover
                    .as_ref()
                    .is_some_and(matches)
                {
                    self.close_system_popover(cx);
                } else if self.plugins.right.popover.as_ref().is_some_and(matches) {
                    self.dismiss_plugin_popover(cx);
                }
            }
            Tab if request.open => {
                let focus = tab.as_ref().and_then(|p| p.focus).unwrap_or(true);
                if focus && migrate {
                    if self
                        .plugins
                        .right
                        .inspector
                        .as_ref()
                        .is_some_and(|s| s.plugin_id == plugin)
                    {
                        self.dismiss_visible_panel(cx);
                    }
                    if self.persistent_panel_owner() == Some(plugin) {
                        self.set_plugin_panel_open(false, cx);
                    }
                }
                let mut next = CommandTab {
                    return_view: None,
                    plugin_id: plugin.into(),
                    title: tab.as_ref().and_then(|t| t.title.clone()).unwrap_or(title),
                    icon: tab
                        .as_ref()
                        .and_then(|t| t.icon.as_deref())
                        .or(icon.as_deref())
                        .and_then(plugin_icon),
                    badge: tab.as_ref().and_then(|t| t.badge.clone()),
                    badge_tone: tab.and_then(|t| t.badge_tone),
                };
                let tabs = self.plugins.tabs_mut(&target);
                if let Some(old) = tabs.items.iter_mut().find(|item| item.plugin_id == plugin) {
                    if !progressive {
                        if !focus || tabs.entries.contains_key(plugin) {
                            next.return_view = old.return_view.take();
                        }
                        *old = next;
                    }
                } else {
                    tabs.items.push(next);
                }
                if let Some(entry) = entry_id {
                    tabs.entries.insert(plugin.into(), entry);
                }
                if focus {
                    if target != self.view {
                        if matches!(self.view, View::Plugin(_)) {
                            if let Some(item) =
                                tabs.items.iter_mut().find(|t| t.plugin_id == plugin)
                            {
                                item.return_view = Some(self.view.clone());
                            }
                        }
                        tabs.active = Some(plugin.into());
                        self.set_view(target, window, cx);
                    } else {
                        self.activate_command_tab(Some(plugin), window, cx);
                    }
                }
                cx.notify();
            }
            Tab if target == self.view => self.close_command_tab(plugin, window, cx),
            Tab => {
                let tabs = self.plugins.tabs_mut(&target);
                tabs.entries.remove(plugin);
                tabs.items.retain(|t| t.plugin_id != plugin);
                tabs.active.take_if(|id| id == plugin);
                cx.notify();
            }
            Panel => {
                let owns = self
                    .plugins
                    .right
                    .inspector
                    .as_ref()
                    .is_some_and(|s| s.plugin_id == plugin);
                let inspector = if request.open {
                    role == Some(RightPanelRole::Inspector)
                        || matches!(&self.view,View::Plugin(id) if id != plugin)
                } else {
                    role.map_or(owns, |r| r == RightPanelRole::Inspector)
                };
                if request.open {
                    if inspector {
                        self.open_inspector(plugin.into(), cx);
                    } else {
                        if !self.plugins.right_panel_allowed(plugin, &self.view) {
                            return Err(RpcError::unavailable("插件右侧面板在当前视图不可用"));
                        }
                        if owns || self.persistent_panel_owner() == Some(plugin) || progressive {
                            self.plugins.right.inspector = None;
                        }
                        self.plugins.right.panel_plugin = Some(plugin.into());
                        self.set_plugin_panel_open(true, cx);
                    }
                    if let Some(entry) = entry_id {
                        let state = self
                            .plugins
                            .right
                            .views
                            .entry(self.view.clone())
                            .or_default();
                        state.last_entry = Some((plugin.into(), entry.clone()));
                        state.preferred_mode = Panel;
                        if let Some(top) = self
                            .plugins
                            .right
                            .inspector
                            .as_mut()
                            .filter(|s| s.plugin_id == plugin)
                        {
                            top.entry_id = Some(entry);
                        } else if let Some(s) = &mut state.active {
                            s.entry_id = Some(entry);
                        }
                    }
                } else if inspector {
                    if owns {
                        self.dismiss_visible_panel(cx);
                    }
                } else if self
                    .plugins
                    .right
                    .panel_plugin
                    .as_deref()
                    .is_none_or(|id| id == plugin)
                {
                    self.set_plugin_panel_open(false, cx);
                }
            }
        }
        if leaving_panel
            && self
                .right_surface()
                .is_some_and(|s| s.plugin_id == plugin && s.mode == mode)
        {
            self.plugins.exiting_panel = None;
            self.set_overlay_open("plugin-right-panel", false, cx);
        }
        Ok(())
    }

    pub(super) fn open_plugin_modal(
        &mut self,
        plugin: String,
        title: Option<String>,
        size: ModalSize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), RpcError> {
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
        let restart_count = card.snapshot.restart_count;
        self.promoted_modal = None;
        self.dismiss_plugin_popover(cx);
        self.close_system_popover(cx);
        if let Some(modal) = self
            .plugins
            .modal
            .as_mut()
            .filter(|modal| modal.plugin_id == plugin && modal.restart_count == restart_count)
        {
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
        Ok(())
    }

    pub(in crate::ui) fn close_plugin_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut modal) = self.plugins.modal.take() else {
            return false;
        };
        let source = self.promoted_modal.take().filter(|source| {
            self.view == source.view
                && self.plugins.scan == source.scan
                && self
                    .plugins
                    .cards
                    .get(&modal.plugin_id)
                    .is_some_and(|card| {
                        card.running()
                            && card.snapshot.enabled
                            && card.snapshot.restart_count == modal.restart_count
                    })
        });
        // 回缩由原卡片或面板接续动画，避免同一内容在退场弹窗中重复挂载。
        let immediate = cx.reduce_motion() || source.as_ref().is_some_and(|s| s.from.is_some());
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
        } else if immediate {
            restore_focus(modal.return_focus.take(), window, cx);
        } else {
            modal.focus.focus(window, cx);
        }
        if let Some(source) = source {
            if let Some(mode) = source.from {
                let command = if source.inspector && mode == tether_plugins::SurfaceMode::Panel {
                    SurfaceCommand::RestoreInspector(source.entry)
                } else {
                    SurfaceCommand::Set(tether_plugins::SetSurfaceParams {
                        entry_id: Some(source.entry),
                        mode: Some(mode),
                        open: true,
                    })
                };
                // 重新校验入口，业务焦点已失效时只关闭弹窗。
                let _ = self.apply_surface(&modal.plugin_id, command, window, cx);
            } else {
                self.plugins
                    .right
                    .views
                    .entry(self.view.clone())
                    .or_default()
                    .auto_open_suppressed = true;
            }
        }
        if immediate {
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
        if let Some(p) = &self.plugins.right.system_popover {
            return !self.plugin_slot_menu_open(PluginSlot::Popover, &p.plugin_id)
                && self.close_system_popover(cx);
        }
        (self.plugins.right.popover.as_ref().is_some_and(|popover| {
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
