//! 业务焦点独立于 GPUI、键盘焦点及呈现槽位。
use super::*;
use crate::FocusContext;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewContext {
    workspace_id: Option<String>,
    session_id: Option<String>,
    #[serde(default)]
    runner_ids: Vec<String>,
}

#[derive(Clone, Default, PartialEq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ViewScope {
    #[serde(skip_deserializing)]
    view: String,
    scope_id: Option<String>,
    workspace_id: Option<String>,
    #[serde(default)]
    session_ids: Vec<String>,
    #[serde(default)]
    pub(super) artifact_paths: Vec<PathBuf>,
}

pub(super) struct ActiveScope {
    pub(super) value: ViewScope,
    pub(super) lifetime: Arc<()>,
}

impl Default for ActiveScope {
    fn default() -> Self {
        Self {
            value: ViewScope {
                view: "command".into(),
                ..Default::default()
            },
            lifetime: Arc::default(),
        }
    }
}

impl ActiveScope {
    // 指挥台自动投影和插件话题可能只列出会话 ID。按需核对真实图片登记，不广播附件路径。
    pub(super) fn allows_file(&self, runtime: &TetherRuntime, path: &Path) -> bool {
        if self.value.artifact_paths.iter().any(|p| p == path) {
            return true;
        }
        for id in &self.value.session_ids {
            let mut cursor = None;
            while let Ok(page) = runtime.list_session_events_page(id, cursor.as_deref(), 64) {
                if page.events.iter().any(|event|matches!(&event.kind,
                    tether_core::SessionEventKind::Prompt{images,..} if images.iter().any(|image|image.path==path))){
                    return true;
                }
                if !page.has_older || page.events.is_empty() {
                    break;
                }
                cursor = Some(page.events[0].id.clone());
            }
        }
        false
    }
}

impl PluginHost {
    fn publish_view_context(&self, snapshot: &PluginSnapshot) {
        self.webviews.changed(snapshot, "view_context");
        let _ = self.events.send(PluginHostEvent {
            plugin_id: snapshot.manifest.id.clone(),
            change: PluginChange::ViewContext,
        });
    }

    pub(super) fn refresh_focus(&self) {
        let mut previous = self.focus.lock().unwrap();
        let app = self.app.lock().unwrap().clone();
        let view = app.active_view.unwrap_or_else(|| "command".into());
        let mut next = FocusContext {
            view: view.clone(),
            ..Default::default()
        };
        let mut scope = ViewScope {
            view: view.clone(),
            ..Default::default()
        };
        if view == "command" {
            next.runner_ids = self
                .runtime
                .runners()
                .into_iter()
                .filter(|r| r.available)
                .map(|r| r.id)
                .collect();
            if let Some(session) = app
                .active_session_id
                .and_then(|id| self.runtime.get_session(&id).ok().flatten())
            {
                next.workspace_id = Some(session.workspace_id);
                next.session_id = Some(session.id);
            } else {
                next.workspace_id = app.active_workspace_id.filter(|id| {
                    self.runtime
                        .list_workspaces()
                        .is_ok_and(|rows| rows.iter().any(|w| w.id == *id))
                });
            }
            scope.scope_id = next.session_id.clone();
            scope.workspace_id = next.workspace_id.clone();
            scope.session_ids.extend(next.session_id.clone());
        } else if let Some(id) = view.strip_prefix("plugin:") {
            if let Ok(plugin) = self.plugin(id) {
                let data = plugin.view.data.lock().unwrap();
                if let Some(saved) = &data.view_scope {
                    scope = saved.clone();
                }
                if let Some(context) = &data.snapshot.view_context {
                    next = context.clone();
                }
            }
        }
        let mut active = self.scope.lock().unwrap();
        if active.value != scope {
            // 同话题新增附件时，保留仍在使用的旧图片。移除授权或切换上下文时立即中止旧流。
            if active.value.view != scope.view
                || active.value.scope_id != scope.scope_id
                || active.value.workspace_id != scope.workspace_id
                || active
                    .value
                    .session_ids
                    .iter()
                    .any(|id| !scope.session_ids.contains(id))
                || active
                    .value
                    .artifact_paths
                    .iter()
                    .any(|p| !scope.artifact_paths.contains(p))
            {
                active.lifetime = Arc::default();
            }
            active.value = scope;
            self.broadcast_topic(&["view_scope"], "app.view_scope_changed", || {
                json!(active.value)
            });
        }
        drop(active);
        if *previous != next {
            *previous = next.clone();
            self.broadcast_topic(&["focus"], "app.focus_changed", || json!(next));
        }
    }

    // 移除工作区会级联删除会话，只收到 WorkspaceChanged；后台视图的缓存也要失效。
    pub(super) fn prune_focus(
        &self,
        deleted: Option<&str>,
        workspaces: Option<&[tether_core::Workspace]>,
    ) {
        for plugin in self.plugins.read().unwrap().values() {
            let mut data = plugin.view.data.lock().unwrap();
            let caller = data.snapshot.manifest.id.clone();
            if let Some(scope) = &mut data.view_scope {
                if workspaces.is_some_and(|rows| {
                    scope
                        .workspace_id
                        .as_ref()
                        .is_some_and(|id| !rows.iter().any(|w| &w.id == id))
                }) {
                    data.view_scope = None;
                } else if workspaces.is_some()
                    || deleted.is_some_and(|id| scope.session_ids.iter().any(|s| s == id))
                {
                    self.filter_scope(scope, &caller);
                }
            }
            let Some(context) = data.snapshot.view_context.as_mut() else {
                continue;
            };
            if context
                .workspace_id
                .as_ref()
                .is_some_and(|id| workspaces.is_some_and(|rows| !rows.iter().any(|w| w.id == *id)))
            {
                context.workspace_id = None;
                context.session_id = None;
            } else if context
                .session_id
                .as_deref()
                .is_some_and(|id| Some(id) == deleted)
            {
                context.session_id = None;
            } else {
                continue;
            }
            self.publish_view_context(&data.snapshot);
        }
        self.refresh_focus();
    }

    fn filter_scope(&self, scope: &mut ViewScope, caller: &str) {
        let roots = self
            .runtime
            .list_workspaces()
            .unwrap_or_default()
            .into_iter()
            .map(|w| w.path)
            .chain([self.settings.data_dir.join(caller)])
            .filter_map(|p| p.canonicalize().ok())
            .collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        scope.session_ids.retain(|id| {
            seen.insert(id.clone())
                && self
                    .runtime
                    .get_session(id)
                    .ok()
                    .flatten()
                    .is_some_and(|s| {
                        scope
                            .workspace_id
                            .as_ref()
                            .is_none_or(|w| *w == s.workspace_id)
                    })
        });
        let mut candidates = BTreeSet::new();
        scope.artifact_paths.retain(|p| {
            p.is_absolute()
                && p.is_file()
                && p.canonicalize().as_ref().ok() == Some(p)
                && candidates.insert(p.clone())
        });
        let mut allowed = candidates
            .iter()
            .filter(|p| roots.iter().any(|root| p.starts_with(root)))
            .cloned()
            .collect::<BTreeSet<_>>();
        // 仅使用持久化 Prompt.images，不解析文本、工具输出或 changed_files。
        for id in &scope.session_ids {
            if allowed.len() == candidates.len() {
                break;
            }
            for event in self.runtime.list_session_events(id).unwrap_or_default() {
                if let tether_core::SessionEventKind::Prompt { images, .. } = event.kind {
                    for image in images {
                        if candidates.contains(&image.path) {
                            allowed.insert(image.path);
                        }
                    }
                }
            }
        }
        scope.artifact_paths.retain(|p| allowed.contains(p));
    }

    fn validate_context(&self, context: &mut FocusContext) -> Result<(), RpcError> {
        if let Some(id) = &context.session_id {
            let session = self
                .runtime
                .get_session(id)
                .map_err(|e| RpcError::internal(e.to_string()))?
                .ok_or_else(|| RpcError::not_found("会话不存在"))?;
            if context
                .workspace_id
                .as_ref()
                .is_some_and(|w| w != &session.workspace_id)
            {
                return Err(RpcError::invalid_params("会话不属于指定工作区"));
            }
            context.workspace_id = Some(session.workspace_id);
        }
        if let Some(id) = &context.workspace_id {
            if !self
                .runtime
                .list_workspaces()
                .map_err(|e| RpcError::internal(e.to_string()))?
                .iter()
                .any(|w| w.id == *id)
            {
                return Err(RpcError::not_found("工作区不存在"));
            }
        }
        Ok(())
    }

    pub(super) fn focus_rpc(
        &self,
        ctx: &RpcDispatcher,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let caller = &ctx.manifest.id;
        if !params.is_object() {
            return Err(RpcError::invalid_params("需要对象参数"));
        }
        match method {
            "app.get_view_scope" if params == json!({}) => {
                Ok(json!(self.scope.lock().unwrap().value))
            }
            "app.get_view_scope" => Err(RpcError::invalid_params("需要空对象参数")),
            "app.set_view_scope" => {
                if !ctx.manifest.slots.contains(&PluginSlot::MainView) {
                    return Err(RpcError::new("forbidden", "仅主视图插件可设置视图作用域"));
                }
                let mut scope: ViewScope = parse(params)?;
                scope.view = format!("plugin:{caller}");
                self.validate_context(&mut FocusContext {
                    workspace_id: scope.workspace_id.clone(),
                    ..Default::default()
                })?;
                self.filter_scope(&mut scope, caller);
                {
                    let mut data = ctx.view.data.lock().unwrap();
                    if !data.snapshot.enabled
                        || (ctx.webview_origin.is_none() && data.rpc.is_none())
                    {
                        return Err(RpcError::unavailable("插件未运行"));
                    }
                    data.view_scope = Some(scope);
                }
                self.refresh_focus();
                Ok(json!({"ok":true}))
            }
            "app.set_view_context" => {
                if !ctx.manifest.slots.contains(&PluginSlot::MainView) {
                    return Err(RpcError::new("forbidden", "仅主视图插件可设置业务上下文"));
                }
                let input: ViewContext = parse(params)?;
                let mut context = FocusContext {
                    view: format!("plugin:{caller}"),
                    workspace_id: input.workspace_id,
                    session_id: input.session_id,
                    runner_ids: input.runner_ids,
                };
                self.validate_context(&mut context)?;
                {
                    let mut data = ctx.view.data.lock().unwrap();
                    if !data.snapshot.enabled
                        || (ctx.webview_origin.is_none() && data.rpc.is_none())
                    {
                        return Err(RpcError::unavailable("插件未运行"));
                    }
                    if data.snapshot.view_context.as_ref() == Some(&context) {
                        return Ok(json!({"ok":true}));
                    }
                    data.snapshot.view_context = Some(context);
                    self.publish_view_context(&data.snapshot);
                }
                self.refresh_focus();
                Ok(json!({"ok":true}))
            }
            "app.get_focus_context" if params != json!({}) => {
                Err(RpcError::invalid_params("需要空对象参数"))
            }
            "app.get_focus_context" => Ok(json!(*self.focus.lock().unwrap())),
            _ => unreachable!(),
        }
    }
}
