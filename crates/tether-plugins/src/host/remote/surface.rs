use super::*;
use crate::{HeaderActionPlacement, SurfaceMode};
use tokio::sync::oneshot;

#[derive(Clone, Default)]
pub(in crate::host) enum ActionOrigin {
    #[default]
    Unknown,
    Desktop,
    Remote(Surface),
}

#[derive(Clone, PartialEq, Eq)]
struct Selection {
    plugin_id: String,
    entry_id: Option<String>,
    mode: SurfaceMode,
    slot: PluginSlot,
}

impl Selection {
    fn notify(
        &self,
        process: Option<&RpcClient>,
        page: Option<&RpcClient>,
        surface: &str,
        visible: bool,
    ) {
        let Some(entry_id) = &self.entry_id else {
            return;
        };
        let change = json!({"entry_id":entry_id,"mode":self.mode,"visible":visible});
        if let Some(process) = process {
            process.try_notify("ui.surface_changed", change.clone());
        }
        if let Some(page) = page {
            page.try_notify("plugins.webview_event", json!({"plugin_id":self.plugin_id,"surface_id":surface,"event":"ui.surface_changed","params":change}));
        }
    }
}

#[derive(Default)]
pub(super) struct SurfaceState {
    right_panel: Value,
    active_main: Option<(String, bool)>,
    right_surface: Option<Selection>,
    command_tabs: Vec<Value>,
    popover: Value,
    modal: Value,
    // 外层表以 (caller_id, surface_id) 为键。释放视口时丢弃发送端，等待方按取消处理。
    pub(super) dialogs: BTreeMap<String, oneshot::Sender<Value>>,
}

impl SurfaceState {
    pub(super) fn acknowledge(
        &mut self,
        data: &PluginData,
        slot: PluginSlot,
        visible: bool,
        surface: &str,
        page: Option<&RpcClient>,
    ) {
        let m = &data.snapshot.manifest;
        let before = self.right_surface.clone();
        self.update(m, slot, visible, &Value::Null);
        if let Some(old) = before.filter(|s| {
            s.slot == PluginSlot::Modal
                && s.plugin_id == m.id
                && self.right_surface.as_ref() != Some(s)
        }) {
            old.notify(data.rpc.as_deref(), page, surface, false);
        }
    }

    pub(super) fn update(
        &mut self,
        m: &PluginManifest,
        slot: PluginSlot,
        open: bool,
        params: &Value,
    ) {
        let id = &m.id;
        if slot == PluginSlot::MainView {
            if open {
                self.active_main = Some((
                    format!("plugin:{id}"),
                    m.entries
                        .rail
                        .as_ref()
                        .is_some_and(|rail| rail.context_actions),
                ));
            } else if self
                .active_main
                .as_ref()
                .is_some_and(|(v, _)| v.strip_prefix("plugin:") == Some(id))
            {
                self.active_main = None;
            }
            if self.right_surface.as_ref().is_some_and(|s| {
                s.slot == PluginSlot::Modal
                    && self
                        .active_main
                        .as_ref()
                        .and_then(|(view, _)| view.strip_prefix("plugin:"))
                        != Some(&s.plugin_id)
            }) {
                self.right_surface = None;
                self.modal = Value::Null;
            }
            return;
        }
        if (!open || (slot == PluginSlot::Modal && !params.is_null()))
            && self
                .right_surface
                .as_ref()
                .is_some_and(|s| s.slot == slot && (s.plugin_id == *id || open))
        {
            self.right_surface = None;
        }
        if open && params.is_null() {
            let mode = match slot {
                PluginSlot::Popover => Some(SurfaceMode::Card),
                PluginSlot::RightPanel => Some(SurfaceMode::Panel),
                PluginSlot::CommandTab => Some(SurfaceMode::Tab),
                _ => None,
            };
            if let Some(mode) = mode {
                let mut entries = m.entries.header_actions.iter().filter(|a| {
                    a.surface_slot(mode) == slot && a.surface_modes(&m.slots).contains(&mode)
                });
                let entry = entries.next().filter(|_| entries.next().is_none());
                if !entry.is_some_and(|a| a.placement == HeaderActionPlacement::System)
                    && self.right_surface.as_ref().is_none_or(|s| {
                        s.slot != PluginSlot::Modal && (s.plugin_id != *id || mode != s.mode)
                    })
                {
                    self.right_surface = Some(Selection {
                        plugin_id: id.clone(),
                        entry_id: entry.map(|a| a.id.clone()),
                        mode,
                        slot,
                    });
                }
            }
        }
        let title = params["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&m.name);
        if slot == PluginSlot::CommandTab {
            if !open {
                self.command_tabs.retain(|t| t["plugin_id"] != *id);
                return;
            }
            let focus = params["focus"].as_bool().unwrap_or(true);
            let mut found = false;
            for tab in &mut self.command_tabs {
                let own = tab["plugin_id"] == *id;
                if own {
                    found = true;
                    if params["title"].is_string() {
                        tab["title"] = json!(title);
                    }
                }
                if focus {
                    tab["active"] = json!(own);
                }
            }
            if !found {
                self.command_tabs
                    .push(json!({"plugin_id":id,"title":title,"active":focus}));
            }
            return;
        }
        let current = match slot {
            PluginSlot::RightPanel => &mut self.right_panel,
            PluginSlot::Popover => &mut self.popover,
            PluginSlot::Modal => &mut self.modal,
            _ => return,
        };
        if !open {
            if current["plugin_id"] == *id {
                *current = Value::Null;
            }
            return;
        }
        // 手机随后确认槽位可见时，保留打开指令里的标题、动作和显示模式。
        if params.is_null() && current["plugin_id"] == *id {
            return;
        }
        *current = match slot {
            PluginSlot::RightPanel => {
                json!({"plugin_id":id,"open":true,"mode":params["mode"].as_str().unwrap_or("overlay")})
            }
            PluginSlot::Modal => {
                json!({"plugin_id":id,"title":title,"size":params["size"].as_str().unwrap_or("md")})
            }
            PluginSlot::Popover => {
                let action = params["action_id"]
                    .as_str()
                    .or_else(|| {
                        m.entries
                            .header_actions
                            .iter()
                            .find(|a| a.mode == crate::HeaderActionMode::Popover)
                            .map(|a| a.id.as_str())
                    })
                    .unwrap_or_default();
                json!({"plugin_id":id,"action_id":action,"mode":"overlay","pinned":false})
            }
            _ => return,
        };
    }
}

impl RpcDispatcher {
    // 保持与可见性更新一致的加锁顺序。选取目标、投递和登记表单在同一临界区完成。
    fn route<T>(
        &self,
        f: impl FnOnce(&mut RemoteViews, BTreeSet<Surface>, bool, &ActionOrigin) -> T,
    ) -> T {
        let id = &self.manifest.id;
        let data = self.view.data.lock().unwrap();
        let origin = self
            .webview_origin
            .as_ref()
            .unwrap_or(&data.last_action_origin);
        let desktop = matches!(origin, ActionOrigin::Unknown)
            && (data
                .slot_visibility
                .values()
                .any(|owners| owners.contains("desktop"))
                || self
                    .view
                    .webviews
                    .active
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|v| v.plugin_id == *id));
        let mut remote = self.view.webviews.remote.lock().unwrap();
        match origin {
            ActionOrigin::Desktop => return f(&mut remote, BTreeSet::new(), false, origin),
            ActionOrigin::Remote(key) => {
                return f(&mut remote, BTreeSet::from([key.clone()]), true, origin)
            }
            ActionOrigin::Unknown => {}
        }
        let mut targets: BTreeSet<_> = data
            .slot_visibility
            .values()
            .flatten()
            .filter_map(|owner| {
                let (caller, surface) = owner.strip_prefix("remote:")?.split_once(':')?;
                Some((caller.to_owned(), surface.to_owned()))
            })
            .collect();
        targets.extend(
            remote
                .active
                .iter()
                .filter(|(_, v)| v.plugin_id == *id)
                .map(|(k, _)| k.clone()),
        );
        let remote_only = !desktop && !targets.is_empty();
        f(&mut remote, targets, remote_only, origin)
    }

    pub(in crate::host) fn remote_only(&self) -> bool {
        self.route(|_, _, remote_only, _| remote_only)
    }

    pub(in crate::host) async fn app_state(&self, params: Value) -> Result<Value, RpcError> {
        let base = self
            .bridge
            .call_app(&self.manifest.id, "app.get_state", params)
            .await;
        let overlays = self.route(|remote, targets, remote_only, _| {
            if !remote_only {
                return None;
            }
            let state = remote
                .states
                .entry(targets.into_iter().next()?)
                .or_default();
            let panel = if state.right_panel.is_null() {
                json!({"open": false, "plugin_id": null, "mode": "overlay"})
            } else {
                state.right_panel.clone()
            };
            Some(json!({
                "right_panel": panel,
                "right_surface": state.right_surface.as_ref().map(|s| json!({
                    "plugin_id":s.plugin_id,"entry_id":s.entry_id,"mode":s.mode,"visible":true
                })),
                "command_tabs": state.command_tabs,
                "popover": state.popover,
                "modal": state.modal
            }))
        });
        let Some(Value::Object(overlays)) = overlays else {
            return base;
        };
        let mut state = match base {
            Ok(Value::Object(state)) => state,
            Err(e) if e.code != "unavailable" => return Err(e),
            _ => {
                let host = self
                    .host
                    .upgrade()
                    .ok_or_else(|| RpcError::unavailable("宿主已退出"))?;
                let mut state = json!(*host.app.lock().unwrap());
                let mode = *host.motion_mode.lock().unwrap();
                state["motion_mode"] = json!(mode);
                state["reduce_motion"] = json!(mode == PluginMotionMode::Crisp);
                std::mem::take(state.as_object_mut().unwrap())
            }
        };
        state.extend(overlays);
        Ok(Value::Object(state))
    }

    pub(in crate::host) async fn navigate(&self, params: Value) -> Result<Value, RpcError> {
        let origin = self.route(|_, _, _, origin| origin.clone());
        let ActionOrigin::Remote((caller, surface)) = origin else {
            return self
                .bridge
                .call_app(&self.manifest.id, "app.navigate", params)
                .await;
        };
        #[derive(Deserialize)]
        struct Navigate {
            view: String,
            plugin_id: Option<String>,
            session_id: Option<String>,
        }
        let p: Navigate = parse(params)?;
        let (view, plugin_id) = match p.view.as_str() {
            "brain_web" => ("bot_web".to_owned(), None),
            "command" | "plugins" | "settings" | "bot_web" => (p.view, None),
            view => {
                let id = if view == "plugin" {
                    p.plugin_id.as_deref().unwrap_or(&self.manifest.id)
                } else {
                    view.strip_prefix("plugin:").unwrap_or(view)
                };
                let host = self
                    .host
                    .upgrade()
                    .ok_or_else(|| RpcError::unavailable("宿主已退出"))?;
                let target = PluginHost(host).plugin(id).map_err(webview_rpc_error)?;
                let data = target.view.data.lock().unwrap();
                if !data.snapshot.enabled
                    || !data.snapshot.manifest.slots.contains(&PluginSlot::MainView)
                {
                    return Err(RpcError::not_found("未找到目标视图"));
                }
                (format!("plugin:{id}"), Some(id.to_owned()))
            }
        };
        let remote = self.view.webviews.remote.lock().unwrap();
        let rpc = remote
            .subscribers
            .get(&caller)
            .ok_or_else(|| RpcError::unavailable("远程宿主未订阅 plugins"))?;
        if !rpc.try_notify(
            "plugins.surface_event",
            json!({
                "plugin_id":self.manifest.id,"surface_id":surface,"kind":"navigate",
                "params":{"view":view,"plugin_id":plugin_id,"session_id":p.session_id}
            }),
        ) {
            return Err(RpcError::unavailable("无法投递远程导航"));
        }
        Ok(json!({}))
    }

    pub(in crate::host) async fn show_dialog(&self, params: Value) -> Result<Value, RpcError> {
        let request_id = uuid::Uuid::new_v4().to_string();
        let pending = self.route(|remote, targets, remote_only, _| -> Result<_, RpcError> {
            if !remote_only {
                return Ok(None);
            }
            let dialog: crate::DialogSpec = parse(params.get("dialog").unwrap_or(&params).clone())?;
            for field in &dialog.fields {
                use crate::SettingKind;
                if field.kind == SettingKind::Select {
                    let mut values = BTreeSet::new();
                    if !field.options.as_ref().is_some_and(|options| {
                        !options.is_empty()
                            && options.iter().all(|o| {
                                !o.value.trim().is_empty()
                                    && !o.label.trim().is_empty()
                                    && values.insert(&o.value)
                            })
                    }) {
                        return Err(RpcError::invalid_params(format!(
                            "表单字段 {} 的选项为空、无效或重复",
                            field.key
                        )));
                    }
                }
                // 显式 null 与缺省均反序列化为 None。必填文本允许以空字符串开始编辑。
                if let Some(value) = &field.default {
                    let valid = match field.kind {
                        SettingKind::Boolean => value.is_boolean(),
                        SettingKind::Number => value.as_f64().is_some_and(f64::is_finite),
                        SettingKind::Select => field.accepts(value),
                        SettingKind::Text
                        | SettingKind::Textarea
                        | SettingKind::Runner
                        | SettingKind::Workspace
                        | SettingKind::Bot => value.is_string(),
                    };
                    if !valid {
                        return Err(RpcError::invalid_params(format!(
                            "表单字段 {} 的默认值无效",
                            field.key
                        )));
                    }
                }
            }
            let key = targets
                .into_iter()
                .find(|key| remote.subscribers.contains_key(&key.0))
                .ok_or_else(|| RpcError::unavailable("远程宿主未订阅 plugins"))?;
            let (tx, rx) = oneshot::channel();
            if !remote.subscribers[&key.0].try_notify(
                "plugins.surface_event",
                json!({
                    "plugin_id":self.manifest.id,"surface_id":key.1,"kind":"dialog",
                    "params":{"request_id":request_id,"dialog":dialog}
                }),
            ) {
                return Err(RpcError::unavailable("无法投递远程表单"));
            }
            remote
                .states
                .entry(key.clone())
                .or_default()
                .dialogs
                .insert(request_id.clone(), tx);
            Ok(Some((key, rx)))
        })?;
        let Some((key, rx)) = pending else {
            return self
                .bridge
                .call_app(&self.manifest.id, "ui.show_dialog", params)
                .await;
        };
        if let Ok(Ok(reply)) = tokio::time::timeout(Duration::from_secs(600), rx).await {
            return Ok(reply);
        }
        if let Some(state) = self
            .view
            .webviews
            .remote
            .lock()
            .unwrap()
            .states
            .get_mut(&key)
        {
            state.dialogs.remove(&request_id);
        }
        Ok(json!({"submitted":false,"values":{}}))
    }

    pub(in crate::host) async fn surface_event(
        &self,
        method: &str,
        kind: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let id = &self.manifest.id;
        let progressive = method == "ui.set_surface";
        let entry_id = params["entry_id"]
            .as_str()
            .or_else(|| params["action_id"].as_str());
        let requested = match kind {
            "popover" => Some(SurfaceMode::Card),
            "right_panel" => Some(SurfaceMode::Panel),
            "command_tab" => Some(SurfaceMode::Tab),
            "modal" if progressive => Some(SurfaceMode::Tab),
            "toast" | "modal" => None,
            _ => return Err(RpcError::invalid_params("未知表面类型")),
        };
        let mut candidates = self.manifest.entries.header_actions.iter().filter(|entry| {
            entry_id.is_none_or(|id| entry.id == id)
                && requested.is_some_and(|mode| {
                    (progressive || entry.surface_slot(mode) == mode.slot())
                        && entry.surface_modes(&self.manifest.slots).contains(&mode)
                })
        });
        let entry = candidates.next().filter(|_| candidates.next().is_none());
        let system = entry.is_some_and(|e| e.placement == HeaderActionPlacement::System);
        let open = params["open"] == true;
        let focus = params["focus"] != false;
        let tracked = requested.is_some() && !system && focus && params["role"] != "inspector";
        let process = self.view.data.lock().unwrap().rpc.clone();
        let focus_context = self
            .host
            .upgrade()
            .map(|h| h.focus.lock().unwrap().clone())
            .unwrap_or_default();
        let (has_remote, remote_only) = self.route(|remote, targets, remote_only, origin| {
            let has_remote = !targets.is_empty();
            if (kind != "toast" && matches!(origin, ActionOrigin::Desktop))
                || (!has_remote && progressive)
            {
                return Ok((false, false));
            }
            if !has_remote || (kind == "toast" && !matches!(origin, ActionOrigin::Remote(_))) {
                for rpc in remote.subscribers.values() {
                    rpc.try_notify(
                        "plugins.surface_event",
                        json!({"plugin_id":id,"surface_id":null,"kind":kind,"params":params}),
                    );
                }
                return Ok((has_remote, remote_only));
            }
            for key in targets {
                let Some(rpc) = remote.subscribers.get(&key.0) else {
                    if remote_only {
                        return Err(RpcError::unavailable("远程宿主未订阅 plugins"));
                    }
                    continue;
                };
                let page_active = remote
                    .active
                    .get(&key)
                    .is_some_and(|page| page.plugin_id == *id);
                let notify = |selection: &Selection, visible| {
                    selection.notify(
                        process.as_deref(),
                        page_active.then_some(rpc.as_ref()),
                        &key.1,
                        visible,
                    );
                };
                let state = remote.states.entry(key.clone()).or_default();
                if open
                    && requested.is_some()
                    && (progressive
                        || self
                            .manifest
                            .entries
                            .header_actions
                            .iter()
                            .any(|e| e.explicit()))
                {
                    let Some(action) = entry else {
                        return Err(RpcError::invalid_params("无法确定入口"));
                    };
                    let (view, accepts) = state
                        .active_main
                        .as_ref()
                        .map_or(("command", false), |(v, a)| (v.as_str(), *a));
                    if !action.accepts_view(&self.manifest, view, accepts)
                        || !action.requires.iter().all(|r| {
                            use crate::ContextRequirement::*;
                            focus_context.view == view
                                && match r {
                                    Workspace => focus_context.workspace_id.is_some(),
                                    Session => focus_context.session_id.is_some(),
                                    Runners => !focus_context.runner_ids.is_empty(),
                                }
                        })
                    {
                        if remote_only {
                            return Err(RpcError::unavailable("当前视图不接纳该入口"));
                        }
                        continue;
                    }
                }
                let send = |kind: &str, params: &Value| {
                    if rpc.try_notify(
                        "plugins.surface_event",
                        json!({
                            "plugin_id":id,"surface_id":key.1,"kind":kind,"params":params
                        }),
                    ) {
                        Ok(())
                    } else {
                        Err(RpcError::unavailable("无法投递远程形态"))
                    }
                };
                if kind == "toast" {
                    send(kind, &params)?;
                    continue;
                }
                let before = state.right_surface.clone();
                let previous = before.as_ref().filter(|s| s.plugin_id == *id);
                let mode = if progressive && params.get("mode").is_none() {
                    previous
                        .filter(|s| s.entry_id.as_deref() == entry_id)
                        .map(|s| s.mode)
                        .or(requested)
                } else {
                    requested
                };
                let target = mode.map(|mode| Selection {
                    plugin_id: id.clone(),
                    entry_id: entry.map(|e| e.id.clone()),
                    mode,
                    slot: entry.map_or(mode.slot(), |e| e.surface_slot(mode)),
                });
                let slot = target.as_ref().map_or(PluginSlot::Modal, |s| s.slot);
                if tracked {
                    if progressive && (open == (before == target)) {
                        continue;
                    }
                    if let Some(old) = previous.filter(|s| open && s.slot != slot) {
                        send(old.mode.kind_in(old.slot), &json!({"open":false}))?;
                        state.update(&self.manifest, old.slot, false, &Value::Null);
                        notify(old, false);
                    }
                }
                if system
                    && progressive
                    && (open
                        == (state.popover["plugin_id"] == *id
                            && state.popover["action_id"].as_str() == entry_id))
                {
                    continue;
                }
                let payload = if !progressive {
                    params.clone()
                } else {
                    match slot {
                        PluginSlot::Popover => json!({"open":open,"action_id":entry_id}),
                        PluginSlot::Modal if open => json!({"open":true,"size":"full"}),
                        _ => json!({"open":open}),
                    }
                };
                send(mode.map_or(kind, |m| m.kind_in(slot)), &payload)?;
                state.update(&self.manifest, slot, open, &payload);
                if tracked && open {
                    state.right_surface = target.clone();
                }
                if before != state.right_surface {
                    if let Some(old) = previous.filter(|s| s.slot == slot) {
                        notify(old, false);
                    }
                    if tracked && open {
                        if let Some(next) = &target {
                            notify(next, true);
                        }
                    }
                }
                if system {
                    if let Some(next) = &target {
                        notify(next, open);
                    }
                }
            }
            Ok((has_remote, remote_only))
        })?;
        if remote_only {
            return Ok(json!({}));
        }
        match self.bridge.call_app(id, method, params).await {
            Err(e) if has_remote && e.code == "unavailable" => Ok(json!({})),
            result => result,
        }
    }
}
