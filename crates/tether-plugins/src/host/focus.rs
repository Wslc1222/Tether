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
        } else if let Some(id) = view.strip_prefix("plugin:") {
            if let Ok(plugin) = self.plugin(id) {
                let data = plugin.view.data.lock().unwrap();
                if let Some(context) = &data.snapshot.view_context {
                    next = context.clone();
                }
            }
        }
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
