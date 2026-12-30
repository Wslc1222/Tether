use super::*;
use std::{collections::VecDeque, sync::Arc};

#[derive(Deserialize)]
enum Mount {
    #[serde(rename = "plugins.set_slot_visible")]
    Slot {
        plugin_id: String,
        slot: String,
        visible: bool,
    },
    #[serde(rename = "plugins.webview_activate")]
    WebView { plugin_id: Option<String> },
}

pub(super) struct Request {
    id: Id,
    mount: Mount,
}

#[derive(Default)]
pub(super) struct Surface {
    pub(super) session_gen: u64,
    pub(super) supports_bots: bool,
    pub(super) snapshot_sync: bool,
    pub(super) needs_snapshot_sync: bool,
    slots: HashMap<String, HashSet<String>>,
    webview: Option<String>,
    // 宿主并发处理 RPC。每条连接只允许一个挂载变更在途，以保持开关顺序。
    requests: VecDeque<Arc<Request>>,
}

impl Surface {
    fn mounted(&self, plugin: &str, slot: Option<&str>) -> bool {
        if self
            .slots
            .get(plugin)
            .is_some_and(|slots| slot.is_none_or(|s| slots.contains(s)))
        {
            return true;
        }
        // 目标进程可以在宿主回复 visible=true 之前就发出首帧。
        match self.requests.front().map(|r| &r.mount) {
            Some(Mount::Slot {
                plugin_id,
                slot: name,
                visible: true,
            }) if plugin_id == plugin && slot.is_none_or(|s| s == name) => true,
            Some(Mount::WebView {
                plugin_id: Some(id),
            }) if slot.is_none() && id == plugin => true,
            _ => slot.is_none() && self.webview.as_deref() == Some(plugin),
        }
    }
}

impl Target {
    pub(super) fn surface_id(&self) -> String {
        match &self.conn_id {
            ConnKey::Lan(id) => format!("lan:{id}:{}", self.session_gen),
            ConnKey::Relay(id) => format!("relay:{id}:{}", self.session_gen),
        }
    }
}

impl Bridge {
    pub(super) fn authenticate_surface(
        &mut self,
        conn_id: ConnKey,
        device_id: String,
        supports_bots: bool,
    ) -> &mut Surface {
        self.session_gen += 1;
        self.authenticated.insert(conn_id.clone(), device_id);
        self.surfaces
            .entry(conn_id)
            .insert_entry(Surface {
                session_gen: self.session_gen,
                supports_bots,
                ..Default::default()
            })
            .into_mut()
    }

    pub(super) fn target(&self, conn_id: ConnKey) -> Target {
        Target {
            session_gen: self.surfaces.get(&conn_id).map_or(0, |s| s.session_gen),
            conn_id,
            socket: self.socket,
        }
    }

    pub(super) fn mount(&mut self, target: Target, id: Id, method: &str, params: Value) {
        if params.get("plugin_id").is_none() {
            self.rpc_result(
                &target,
                id,
                Err(Error::new("invalid_params", "缺少 plugin_id")),
            );
            return;
        }
        let Ok(mount) = serde_json::from_value::<Mount>(json!({(method):params})) else {
            self.rpc_result(
                &target,
                id,
                Err(Error::new("invalid_params", "插件挂载参数无效")),
            );
            return;
        };
        let surface = self.surfaces.get_mut(&target.conn_id).expect("已认证视口");
        let request = Arc::new(Request { id, mount });
        surface.requests.push_back(request.clone());
        if surface.requests.len() == 1 {
            self.start_mount(target, request);
        }
    }

    fn start_mount(&mut self, target: Target, request: Arc<Request>) {
        let (method, params) = match &request.mount {
            Mount::Slot {
                plugin_id,
                slot,
                visible,
            } => (
                "plugins.set_slot_visible",
                json!({"plugin_id":plugin_id,"slot":slot,"visible":visible,"surface_id":target.surface_id()}),
            ),
            Mount::WebView { plugin_id } => (
                "plugins.webview_activate",
                json!({"plugin_id":plugin_id,"surface_id":target.surface_id()}),
            ),
        };
        self.call(method, params, Call::Mount { target, request });
    }

    pub(super) fn mount_finished(
        &mut self,
        target: Target,
        request: Arc<Request>,
        reply: Result<Value, Error>,
    ) {
        let Some(surface) = self
            .surfaces
            .get_mut(&target.conn_id)
            .filter(|s| s.requests.front().is_some_and(|r| Arc::ptr_eq(r, &request)))
        else {
            // 客户端在挂载响应前离线，成功的迟到挂载仍须释放。
            if reply.is_ok() {
                match &request.mount {
                    Mount::Slot {
                        plugin_id,
                        slot,
                        visible: true,
                    } => self.hide_slot(&target.surface_id(), plugin_id, slot),
                    Mount::WebView { plugin_id: Some(_) } => {
                        self.close_webview(&target.surface_id())
                    }
                    _ => {}
                }
            }
            return;
        };
        surface.requests.pop_front();
        if reply.is_ok() {
            match &request.mount {
                Mount::Slot {
                    plugin_id,
                    slot,
                    visible: true,
                } => {
                    surface
                        .slots
                        .entry(plugin_id.clone())
                        .or_default()
                        .insert(slot.clone());
                }
                Mount::Slot {
                    plugin_id,
                    slot,
                    visible: false,
                } => {
                    if let Some(slots) = surface.slots.get_mut(plugin_id) {
                        slots.remove(slot);
                        if slots.is_empty() {
                            surface.slots.remove(plugin_id);
                        }
                    }
                }
                Mount::WebView { plugin_id } => surface.webview.clone_from(plugin_id),
            }
        }
        if let Some(next) = surface.requests.front().cloned() {
            self.start_mount(target.clone(), next);
        }
        self.upload_result(target, request.id.clone(), reply);
    }

    fn hide_slot(&mut self, surface_id: &str, plugin: &str, slot: &str) {
        self.outbox.push(Frame::event(
            "plugins.set_slot_visible",
            json!({"plugin_id":plugin,"slot":slot,"visible":false,"surface_id":surface_id}),
        ));
    }

    fn close_webview(&mut self, surface_id: &str) {
        self.outbox.push(Frame::event(
            "plugins.webview_activate",
            json!({"plugin_id":null,"surface_id":surface_id}),
        ));
    }

    pub(super) fn disconnect(&mut self, conn: &ConnKey) -> bool {
        if let Some(surface) = self.surfaces.remove(conn) {
            let surface_id = Target {
                conn_id: conn.clone(),
                socket: self.socket,
                session_gen: surface.session_gen,
            }
            .surface_id();
            for (plugin, slots) in surface.slots {
                for slot in slots {
                    self.hide_slot(&surface_id, &plugin, &slot);
                }
            }
            if surface.webview.is_some() {
                self.close_webview(&surface_id);
            }
            self.outbox.push(Frame::event(
                "plugins.release_surface",
                json!({"surface_id":surface_id}),
            ));
        }
        self.authenticated.remove(conn).is_some()
    }

    pub(super) fn live_plugin_event(&mut self, event: String, mut data: Value) {
        // 先校验再分流，未知形态既不广播，也不投递给定向连接。
        if event == "plugins.surface_event"
            && !matches!(
                data["kind"].as_str(),
                Some(
                    "modal"
                        | "right_panel"
                        | "popover"
                        | "command_tab"
                        | "toast"
                        | "navigate"
                        | "dialog"
                )
            )
        {
            return;
        }
        // 定向消息不占用 Feed 的全局序号，也不保留视图树。
        if event == "plugins.webview_event" || event == "plugins.surface_event" {
            let surface = data.as_object_mut().and_then(|v| v.remove("surface_id"));
            if let Some(Value::String(surface)) = surface {
                let Some(conn) = self
                    .surfaces
                    .keys()
                    .find(|key| self.target((*key).clone()).surface_id() == surface)
                else {
                    return;
                };
                let target = self.target(conn.to_owned());
                if self.is_authenticated(&target) {
                    if !self.surfaces[conn].supports_bots
                        && data["kind"] == "navigate"
                        && data["params"]["view"] == "bot_web"
                    {
                        data["params"]["view"] = "brain_web".into();
                    }
                    self.forward(
                        &target,
                        json!({"type":"event","seq":0,"event":event,"data":data}),
                    );
                }
                return;
            }
            if event == "plugins.webview_event"
                || matches!(data["kind"].as_str(), Some("navigate" | "dialog"))
            {
                return;
            }
        }
        let Some(plugin) = data["plugin_id"].as_str() else {
            return;
        };
        let slot = match event.as_str() {
            "plugins.surface_event" => None,
            "plugins.view_updated" | "plugins.view_patched" => match data["slot"].as_str() {
                Some(slot) => Some(slot),
                None => return,
            },
            _ => return,
        };
        let all = slot.is_none() && matches!(data["kind"].as_str(), Some("toast" | "command_tab"));
        let payload = json!({"type":"event","seq":0,"event":event,"data":data});
        self.broadcast(payload, false, |s| all || s.mounted(plugin, slot));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_surface_kind_is_ignored_even_for_targeted_delivery() {
        let (tx, mut rx) = mpsc::channel(2);
        let mut bridge = Bridge {
            outgoing: Some(tx),
            ..Default::default()
        };
        let conn = ConnKey::Relay("mobile".into());
        bridge.authenticate_surface(conn.clone(), "device".into(), true);
        let id = bridge.target(conn).surface_id();
        for surface in [json!(id), Value::Null] {
            bridge.live_plugin_event(
                "plugins.surface_event".into(),
                json!({"kind":"future","plugin_id":"test","surface_id":surface,"params":{}}),
            );
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn revocation_disconnect_and_late_replies_release_only_their_own_mounts() {
        let (tx, _rx) = mpsc::channel(16);
        let mut bridge = Bridge {
            outgoing: Some(tx),
            ..Default::default()
        };
        let mut pending = None;
        for conn in ["first", "second", "late"] {
            bridge.authenticate_surface(ConnKey::Relay(conn.into()), conn.into(), true);
            let target = bridge.target(ConnKey::Relay(conn.into()));
            for (method, params) in [
                (
                    "plugins.set_slot_visible",
                    json!({"plugin_id":"demo","slot":"main_view","visible":true}),
                ),
                ("plugins.webview_activate", json!({"plugin_id":"demo"})),
            ] {
                bridge.mobile_rpc(target.clone(), Id::Number(1), method.into(), params);
                let Some(Frame::Request { id, .. }) = bridge.outbox.pop() else {
                    panic!("缺少挂载请求")
                };
                let response = Frame::Response {
                    id,
                    ok: true,
                    result: Some(json!({})),
                    error: None,
                };
                if conn == "late" && method == "plugins.webview_activate" {
                    pending = Some(response);
                } else {
                    bridge.host_frame(response);
                }
            }
        }
        bridge.revoke_live_connections("first");
        let releases = |bridge: &Bridge, conn: &str| {
            bridge
                .outbox
                .iter()
                .filter(|f| {
                    matches!(f, Frame::Event {event,params}
                    if params["surface_id"] == conn &&
                    ((event == "plugins.set_slot_visible" && params["visible"] == false)
                    || (event == "plugins.webview_activate" && params["plugin_id"].is_null())))
                })
                .count()
        };
        assert_eq!(releases(&bridge, "relay:first:1"), 2);
        assert_eq!(releases(&bridge, "relay:second:2"), 0);
        bridge.relay_event(relay::Event::Disconnected);
        bridge.host_frame(pending.unwrap());
        assert_eq!(releases(&bridge, "relay:first:1"), 2);
        assert_eq!(releases(&bridge, "relay:second:2"), 2);
        assert_eq!(releases(&bridge, "relay:late:3"), 2);
        assert!(bridge.surfaces.is_empty());
    }

    #[test]
    fn reauthentication_does_not_release_new_mount_on_late_success() {
        let (tx, mut rx) = mpsc::channel(16);
        let mut bridge = Bridge {
            outgoing: Some(tx),
            ..Default::default()
        };
        let mount =
            |bridge: &mut Bridge| {
                bridge.authenticate_surface(ConnKey::Relay("phone".into()), "device".into(), true);
                let target = bridge.target(ConnKey::Relay("phone".into()));
                bridge.mobile_rpc(target.clone(),Id::Number(1),"plugins.set_slot_visible".into(),
                json!({"plugin_id":"demo","slot":"main_view","visible":true,"surface_id":"spoof"}));
                let Some(Frame::Request { id, params, .. }) = bridge.outbox.pop() else {
                    panic!("缺少挂载")
                };
                assert_eq!(params["surface_id"], target.surface_id());
                (
                    target,
                    Frame::Response {
                        id,
                        ok: true,
                        result: Some(json!({})),
                        error: None,
                    },
                )
            };
        let (old, old_reply) = mount(&mut bridge);
        bridge.disconnect(&ConnKey::Relay("phone".into()));
        let (new, new_reply) = mount(&mut bridge);
        assert_ne!(old.surface_id(), new.surface_id());
        bridge.host_frame(new_reply);
        assert_eq!(rx.try_recv().unwrap()["payload"]["ok"], true);
        bridge.host_frame(old_reply);
        assert!(bridge.surfaces[&ConnKey::Relay("phone".into())].mounted("demo", Some("main_view")));
        assert!(bridge.outbox.iter().all(
            |f| matches!(f,Frame::Event{params,..} if params["surface_id"]==old.surface_id())
        ));
        assert!(bridge
            .outbox
            .iter()
            .any(|f| matches!(f,Frame::Event{event,..} if event=="plugins.release_surface")));
        assert!(bridge
            .outbox
            .iter()
            .any(|f| matches!(f,Frame::Event{params,..} if params["visible"]==false)));
        for target in [old, new] {
            bridge.live_plugin_event("plugins.surface_event".into(),json!({"plugin_id":"demo","surface_id":target.surface_id(),"kind":"modal","params":{"open":true}}));
        }
        assert_eq!(rx.try_recv().unwrap()["payload"]["data"]["kind"], "modal");
        assert!(rx.try_recv().is_err());
    }
}
