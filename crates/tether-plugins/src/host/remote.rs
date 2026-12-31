//! 远程宿主只持有视口引用。视图树、插件进程和应用上下文由所有视口共享。
use super::*;
use serde::Deserialize;

mod files;
mod surface;
pub(super) use surface::ActionOrigin;
pub(super) type Surface = (String, String);

#[derive(Default)]
pub(super) struct RemoteViews {
    states: BTreeMap<Surface, surface::SurfaceState>,
    pub(super) active: BTreeMap<Surface, ActiveWebView>,
    // 独立索引避免发送事件时嵌套锁定目标插件与桥接插件。
    subscribers: BTreeMap<String, Arc<RpcClient>>,
}

pub(super) fn redact(mut init: Value, manifest: &PluginManifest) -> Value {
    if let Some(settings) = init["settings"].as_object_mut() {
        for field in manifest.settings.iter().filter(|f| f.secret) {
            settings.remove(&field.key);
        }
    }
    init
}

impl PluginSnapshot {
    fn remote_summary(&self) -> Value {
        let m = &self.manifest;
        let (state, error) = match &self.state {
            PluginState::Stopped => ("stopped", None),
            PluginState::Running => ("running", None),
            // 子进程 stderr 可能包含私密设置，不转发诊断尾部。
            PluginState::Crashed { message } => (
                "crashed",
                Some(message.split(" · stderr：").next().unwrap_or_default()),
            ),
        };
        json!({
            "id":m.id,"name":m.name,"version":m.version,"description":m.description,
            "icon":m.icon,"enabled":self.enabled,"state":state,"error_message":error,
            "has_entry":m.entry.is_some(),"slots":m.slots,"entries":m.entries,"webview":m.webview,
            "view_context":self.view_context,
            "right_panel_width":m.right_panel_width,
            "popover_size":m.popover_size,
            "popover_header":m.popover_header,
            "panel_header":m.panel_header,
            "settings_section_position":m.settings_section_position,
            "rail_badge":self.rail_badge,"header_badges":self.header_badges,
            "status_items":self.status_items,"session_tags":self.session_tags
        })
    }
}

impl WebViewEvents {
    pub(super) fn subscribe_remote(&self, data: &PluginData) {
        let m = &data.snapshot.manifest;
        if !m.remote_surface {
            return;
        }
        let mut remote = self.remote.lock().unwrap();
        if let Some(rpc) = data
            .rpc
            .as_ref()
            .filter(|r| r.is_alive() && data.topics.contains("plugins"))
        {
            remote.subscribers.insert(m.id.clone(), rpc.clone());
        } else {
            remote.subscribers.remove(&m.id);
        }
    }

    pub(super) fn publish(&self, event: &str, params: impl FnOnce() -> Value) {
        let remote = self.remote.lock().unwrap();
        if remote.subscribers.is_empty() {
            return;
        }
        let params = params();
        for rpc in remote.subscribers.values() {
            rpc.try_notify(event, params.clone());
        }
    }

    pub(super) fn changed(&self, s: &PluginSnapshot, change: &str) {
        if change == "removed"
            || (change == "enabled" && !s.enabled)
            || (change == "state" && !matches!(s.state, PluginState::Running))
        {
            for state in self.remote.lock().unwrap().states.values_mut() {
                for slot in [
                    PluginSlot::MainView,
                    PluginSlot::RightPanel,
                    PluginSlot::CommandTab,
                    PluginSlot::Popover,
                    PluginSlot::Modal,
                ] {
                    state.update(&s.manifest, slot, false, &Value::Null);
                }
            }
        }
        let params =
            || json!({"plugin_id":s.manifest.id,"change":change,"plugin":s.remote_summary()});
        self.publish("plugins.changed", params);
        self.notify(None, &["plugins"], "plugins.changed", params);
    }

    pub(super) fn notify_remote(
        &self,
        plugin_id: Option<&str>,
        topics: &[&str],
        event: &str,
        params: &impl Fn() -> Value,
    ) -> bool {
        let remote = self.remote.lock().unwrap();
        let mut delivered = false;
        for ((caller, surface), view) in &remote.active {
            if plugin_id.is_none_or(|id| id == view.plugin_id)
                && subscribes_any(&view.topics, topics)
            {
                if let Some(rpc) = remote.subscribers.get(caller) {
                    delivered |= rpc.try_notify("plugins.webview_event",json!({
                        "plugin_id":view.plugin_id,"surface_id":surface,"event":event,"params":params()
                    }));
                }
            }
        }
        delivered
    }
}

impl PluginHost {
    pub(super) fn update_visibility(
        &self,
        data: &mut PluginData,
        slot: PluginSlot,
        update: impl FnOnce(&mut BTreeSet<String>),
    ) -> bool {
        let owners = data.slot_visibility.entry(slot).or_default();
        let was_visible = !owners.is_empty();
        update(owners);
        let visible = !owners.is_empty();
        if was_visible != visible {
            self.notify_plugin(
                data,
                "ui.slot_state",
                || json!({"slot":slot,"visible":visible}),
            );
        }
        visible
    }

    pub(super) fn disconnect(&self, caller: &str, surface: Option<&str>) {
        let matches = |(owner, id): &Surface| owner == caller && surface.is_none_or(|s| s == id);
        let prefix = format!("remote:{caller}:");
        for plugin in self.plugins.read().unwrap().values() {
            let mut data = plugin.view.data.lock().unwrap();
            if matches!(&data.last_action_origin, ActionOrigin::Remote(key) if matches(key)) {
                data.last_action_origin = ActionOrigin::Unknown;
            }
            let slots: Vec<_> = data.slot_visibility.keys().copied().collect();
            for slot in slots {
                self.update_visibility(&mut data, slot, |owners| {
                    owners.retain(|o| {
                        !o.strip_prefix(&prefix)
                            .is_some_and(|id| surface.is_none_or(|s| s == id))
                    })
                });
            }
        }
        let mut remote = self.webviews.remote.lock().unwrap();
        if surface.is_none() {
            remote.subscribers.remove(caller);
        }
        remote.active.retain(|key, _| !matches(key));
        remote.states.retain(|key, _| !matches(key));
    }

    pub(super) async fn remote_rpc(
        &self,
        caller: &str,
        rpc: &RpcClient,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let surface =
            |id: Option<String>| (caller.to_owned(), id.unwrap_or_else(|| "default".into()));
        let target = |id: &str| self.plugin(id).map_err(webview_rpc_error);
        match method {
            "plugins.list" => {
                let plugins: Vec<_> = self
                    .plugins
                    .read()
                    .unwrap()
                    .values()
                    .map(|p| p.view.data.lock().unwrap().snapshot.remote_summary())
                    .collect();
                Ok(json!({"plugins":plugins}))
            }
            "plugins.get_views" => {
                #[derive(Deserialize)]
                struct Params {
                    plugin_id: String,
                    slots: Option<Vec<PluginSlot>>,
                    #[serde(default)]
                    ensure_started: bool,
                }
                let p: Params = parse(params)?;
                let plugin = target(&p.plugin_id)?;
                if p.ensure_started && plugin.view.data.lock().unwrap().snapshot.enabled {
                    self.ensure_started(&p.plugin_id)
                        .await
                        .map_err(webview_rpc_error)?;
                }
                let data = plugin.view.data.lock().unwrap();
                let s = &data.snapshot;
                let views: BTreeMap<_, _> = s
                    .views
                    .iter()
                    .filter(|(slot, _)| p.slots.as_ref().is_none_or(|slots| slots.contains(slot)))
                    .map(|(slot, root)| (slot, root.as_ref()))
                    .collect();
                Ok(
                    json!({"plugin_id":p.plugin_id,"views":views,"rail_badge":s.rail_badge,"header_badges":s.header_badges,"status_items":s.status_items}),
                )
            }
            "plugins.set_slot_visible" => {
                #[derive(Deserialize)]
                struct Params {
                    plugin_id: String,
                    slot: PluginSlot,
                    visible: bool,
                    surface_id: Option<String>,
                }
                let p: Params = parse(params)?;
                let plugin = target(&p.plugin_id)?;
                let enabled = {
                    let data = plugin.view.data.lock().unwrap();
                    if !data.snapshot.manifest.slots.contains(&p.slot) {
                        return Err(RpcError::invalid_params("插件未声明该槽位"));
                    }
                    data.snapshot.enabled
                };
                if p.visible && enabled {
                    self.ensure_started(&p.plugin_id)
                        .await
                        .map_err(webview_rpc_error)?;
                }
                let key = surface(p.surface_id);
                let owner = format!("remote:{caller}:{}", key.1);
                let mut data = plugin.view.data.lock().unwrap();
                if !rpc.is_alive() {
                    return Err(RpcError::unavailable("远程宿主已断开"));
                }
                {
                    let mut remote = self.webviews.remote.lock().unwrap();
                    let page = remote
                        .active
                        .get(&key)
                        .filter(|page| page.plugin_id == p.plugin_id)
                        .and_then(|_| remote.subscribers.get(caller))
                        .cloned();
                    let state = if p.visible {
                        Some(remote.states.entry(key.clone()).or_default())
                    } else {
                        remote.states.get_mut(&key)
                    };
                    if let Some(state) = state {
                        state.acknowledge(&data, p.slot, p.visible, &key.1, page.as_deref());
                    }
                }
                let merged = self.update_visibility(&mut data, p.slot, |owners| {
                    if p.visible {
                        owners.insert(owner);
                    } else {
                        owners.remove(&owner);
                    }
                });
                Ok(json!({"visible":p.visible,"merged_visible":merged}))
            }
            "plugins.dispatch_action" => {
                #[derive(Deserialize)]
                struct Params {
                    plugin_id: String,
                    action_id: String,
                    #[serde(default)]
                    payload: Value,
                    source: Option<String>,
                    slot: Option<PluginSlot>,
                    surface_id: Option<String>,
                }
                let p: Params = parse(params)?;
                self.dispatch_action(
                    &p.plugin_id,
                    p.action_id,
                    p.payload,
                    p.source.unwrap_or_else(|| "slot".into()),
                    p.slot,
                    Some(surface(p.surface_id)),
                )
                .await
                .map_err(webview_rpc_error)?;
                Ok(json!({"ok":true}))
            }
            "plugins.release_surface" => {
                #[derive(Deserialize)]
                struct Params {
                    surface_id: String,
                }
                let p: Params = parse(params)?;
                self.disconnect(caller, Some(&p.surface_id));
                Ok(json!({"ok":true}))
            }
            "plugins.respond_dialog" => {
                #[derive(Deserialize)]
                struct Params {
                    request_id: String,
                    submitted: bool,
                    #[serde(default)]
                    values: serde_json::Map<String, Value>,
                    surface_id: Option<String>,
                }
                let p: Params = parse(params)?;
                let missing = || RpcError::not_found("未找到该视口的待处理表单");
                let tx = self
                    .webviews
                    .remote
                    .lock()
                    .unwrap()
                    .states
                    .get_mut(&surface(p.surface_id))
                    .and_then(|state| state.dialogs.remove(&p.request_id))
                    .ok_or_else(missing)?;
                tx.send(json!({"submitted":p.submitted,"values":p.values}))
                    .map_err(|_| missing())?;
                Ok(json!({"ok":true}))
            }
            "plugins.set_context" => {
                let fields: BTreeMap<String, Option<String>> = parse(params)?;
                let mut app = self.app.lock().unwrap().clone();
                for (key, value) in fields {
                    match key.as_str() {
                        "active_workspace_id" => app.active_workspace_id = value,
                        "active_session_id" => app.active_session_id = value,
                        _ => return Err(RpcError::invalid_params("未知上下文字段")),
                    }
                }
                self.push_app_state(app);
                Ok(json!({"ok":true}))
            }
            "plugins.webview_init" => {
                #[derive(Deserialize)]
                struct Params {
                    plugin_id: String,
                }
                let p: Params = parse(params)?;
                let plugin = target(&p.plugin_id)?;
                let init = self.webview_init_payload(&p.plugin_id)?;
                let data = plugin.view.data.lock().unwrap();
                Ok(redact(init, &data.snapshot.manifest))
            }
            "plugins.webview_activate" => {
                #[derive(Deserialize)]
                struct Params {
                    plugin_id: Option<String>,
                    surface_id: Option<String>,
                }
                if params.get("plugin_id").is_none() {
                    return Err(RpcError::invalid_params("缺少 plugin_id"));
                }
                let p: Params = parse(params)?;
                let key = surface(p.surface_id);
                if let Some(id) = &p.plugin_id {
                    let plugin = target(id)?;
                    let data = plugin.view.data.lock().unwrap();
                    let m = data.webview_manifest().map_err(webview_rpc_error)?;
                    let mut remote = self.webviews.remote.lock().unwrap();
                    if !rpc.is_alive() {
                        return Err(RpcError::unavailable("远程宿主已断开"));
                    }
                    remote.active.insert(
                        key,
                        ActiveWebView {
                            plugin_id: id.clone(),
                            topics: m.subscribe.iter().cloned().collect(),
                        },
                    );
                } else {
                    self.webviews.remote.lock().unwrap().active.remove(&key);
                }
                Ok(json!({"active_plugin_id":p.plugin_id}))
            }
            "plugins.webview_rpc" => {
                #[derive(Deserialize)]
                struct Params {
                    plugin_id: String,
                    method: String,
                    params: Option<Value>,
                    surface_id: Option<String>,
                }
                let p: Params = parse(params)?;
                self.webview_rpc(
                    &p.plugin_id,
                    &p.method,
                    p.params.unwrap_or_else(|| json!({})),
                    Some(&surface(p.surface_id)),
                )
                .await
            }
            "plugins.read_asset" | "plugins.read_local_image" => {
                #[derive(Deserialize)]
                struct Params {
                    plugin_id: String,
                    path: PathBuf,
                }
                let p: Params = parse(params)?;
                let plugin = target(&p.plugin_id)?;
                let host = PluginHost(self.0.clone());
                let asset = method == "plugins.read_asset";
                tokio::task::spawn_blocking(move || host.read_file(&plugin, &p.path, asset))
                    .await
                    .map_err(|_| RpcError::internal("资源读取任务异常退出"))?
            }
            _ => Err(RpcError::not_found("未知远程宿主方法")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_summary_omits_private_diagnostics_and_matches_event_schema() {
        let manifest: PluginManifest = toml::from_str(
            r#"
protocol_version=3
id="test"
name="测试"
version="1"
entry="private-command"
"#,
        )
        .unwrap();
        let events = broadcast::channel(1).0;
        let webviews = Arc::new(WebViewEvents {
            active: Mutex::default(),
            remote: Mutex::default(),
            events: broadcast::channel(1).0,
        });
        let plugin = Plugin::new(
            None,
            "plugin.toml".into(),
            manifest,
            true,
            &[("private-setting".into(), json!("private-value"))].into(),
            &events,
            &webviews,
        );
        plugin.view.finish(PluginState::Crashed {
            message: "进程退出 · stderr：private-stderr".into(),
        });
        let summary = plugin.view.snapshot().remote_summary();
        assert_eq!(summary["error_message"], "进程退出");
        assert!(!summary.to_string().contains("private"));
        let schema: Value = serde_json::from_str(include_str!(
            "../../../../schemas/plugin-protocol-v3.schema.json"
        ))
        .unwrap();
        let validator = jsonschema::draft202012::new(&schema).unwrap();
        let mut frame = json!({"event":"plugins.changed","params":{"plugin_id":"test","change":"state","plugin":summary}});
        validator.validate(&frame).unwrap();
        frame["params"]["plugin"]["settings_values"] = json!({});
        assert!(!validator.is_valid(&frame));
    }
}
