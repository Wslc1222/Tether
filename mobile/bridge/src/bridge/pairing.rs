use super::*;

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Initiator {
    #[default]
    Phone,
    Host,
}

pub(crate) struct Request {
    pub request_id: String,
    pub device_id: String,
    pub name: String,
    pub sas: String,
    pub expires: Instant,
    pub initiator: Initiator,
    pub target: Target,
}

pub(super) enum DeviceWrite {
    Pair {
        target: Option<Target>,
        device: Device,
    },
    Revoke {
        id: String,
    },
    Rollback {
        id: String,
    },
}

impl DeviceWrite {
    fn id(&self) -> &str {
        match self {
            Self::Pair { device, .. } => &device.id,
            Self::Revoke { id } | Self::Rollback { id } => id,
        }
    }
}

impl Bridge {
    pub(super) fn attach_relay(&self, target: &Target, frame: &mut Value) {
        if matches!(target.conn_id, ConnKey::Relay(_))
            && !self
                .relay_config
                .as_ref()
                .is_some_and(|c| c.url.scheme() == "wss")
        {
            return;
        }
        let raw = self.settings.relay_url.trim();
        if let Some(url) = relay::parse_url(raw).filter(|url| url.scheme() == "wss") {
            let token = &self.settings.relay_access_token;
            frame["relay_config"] = json!({"relay_url":url.as_str().trim_end_matches('/'),"relay_access_token":(!token.is_empty()).then_some(token)});
        } else if raw.is_empty() && self.identity.as_ref().is_some_and(|i| i.had_secure_relay) {
            frame["relay_config"] = json!({"cleared":true});
        }
    }

    pub(super) fn request_lan(
        &mut self,
        target: Target,
        id: String,
        name: String,
        nonce: String,
        initiator: Initiator,
    ) {
        if !auth::valid_device(&id, &name)
            || nonce.len() != 32
            || !nonce
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            self.auth_error(&target, "invalid_params", "手机 ID、名称或随机数无效");
            return;
        }
        let now = Instant::now();
        self.expire_requests(now);
        if self.writing(&id)
            || self.authenticated.contains_key(&target.conn_id)
            || self.writes.iter().any(
                |w| matches!(w,DeviceWrite::Pair{target:Some(t),..} if t.conn_id==target.conn_id),
            )
        {
            self.auth_error(&target, "unavailable", "请等待配对完成或重新连接");
            return;
        }
        self.cancel_requests(
            |r| r.device_id == id || r.target.conn_id == target.conn_id,
            "lan_request_superseded",
        );
        if self.local.requests.len() >= 5 {
            self.auth_error(&target, "unavailable", "待确认请求已满，请稍后重试");
            return;
        }
        self.snapshot_waiters
            .retain(|r| r.target().conn_id != target.conn_id);
        let host = &self.identity.as_ref().unwrap().host_id;
        let sas = lan::sas(&self.local.fingerprint, host, &id, &nonce);
        self.local.next_request = self.local.next_request.wrapping_add(1);
        let request_id = format!("lan-req-{}", self.local.next_request);
        if !self.forward(
            &target,
            json!({"type":"auth.lan_pending","request_id":request_id,"expires_in_sec":60}),
        ) {
            return;
        }
        self.local.requests.push(Request {
            request_id,
            device_id: id,
            name,
            sas,
            initiator,
            target,
            expires: now + Duration::from_secs(60),
        });
        self.pairing_open = false;
        self.call("app.notify",json!({"title":"手机请求局域网配对","body":"请在 Mac 上核对手机显示的六位确认码。","action_id":ui::SETTINGS_ACTION}),Call::Notify);
        self.badge();
        self.render();
    }

    pub(super) fn badge(&mut self) {
        self.outbox.push(Frame::event("ui.set_badge",json!({"target":"header","action_id":ui::STATUS_ACTION,"count":self.local.requests.len()})));
    }

    pub(super) fn cancel_requests(&mut self, matches: impl Fn(&Request) -> bool, code: &str) {
        let removed = self
            .local
            .requests
            .extract_if(.., |r| matches(r))
            .collect::<Vec<_>>();
        if removed.is_empty() {
            return;
        }
        for r in removed {
            self.auth_error(
                &r.target,
                code,
                match code {
                    "lan_request_expired" => "配对请求已过期",
                    "lan_request_superseded" => "已被新的配对请求替换",
                    _ => "Mac 已拒绝配对",
                },
            );
        }
        self.badge();
        self.render();
    }

    pub(super) fn expire_requests(&mut self, now: Instant) {
        self.cancel_requests(|r| r.expires <= now, "lan_request_expired");
    }

    pub(super) fn decide(&mut self, id: &str, allow: bool) {
        self.expire_requests(Instant::now());
        if !allow {
            self.cancel_requests(|r| r.request_id == id, "lan_request_rejected");
            return;
        }
        let Some(index) = self.local.requests.iter().position(|r| r.request_id == id) else {
            return;
        };
        let request = self.local.requests.remove(index);
        self.badge();
        if self.connected(&request.target) {
            self.pair_device(request.target, request.device_id, request.name);
        } else {
            self.render();
        }
    }

    pub(super) fn pair_device(&mut self, target: Target, id: String, name: String) {
        let Ok(token) = auth::token() else {
            self.auth_error(&target, "unavailable", "无法生成手机令牌");
            self.render();
            return;
        };
        self.apply_device_change(DeviceWrite::Pair {
            target: Some(target),
            device: Device { id, name, token },
        });
    }

    // 队列只用于管理操作互斥和 UI 状态。认证与投递始终使用已提交的设备记录。
    pub(super) fn writing(&self, id: &str) -> bool {
        self.writes.iter().any(|w| w.id() == id)
    }

    pub(super) fn apply_device_change(&mut self, change: DeviceWrite) {
        self.cancel_requests(|r| r.device_id == change.id(), "lan_request_superseded");
        self.pairing_open = false;
        self.confirming = None;
        self.notice = None;
        self.writes.push_back(change);
        if self.writes.len() == 1 {
            self.write_next();
        }
        self.render();
    }

    // 队首独占 Keychain 写入。按上一次已提交的设备列表构造下一份完整记录。
    fn write_next(&mut self) {
        while let Some(change) = self.writes.front() {
            let mut updated = self.devices.clone().expect("配对前已加载设备列表");
            match change {
                DeviceWrite::Pair { target, device } => {
                    if !target.as_ref().is_some_and(|t| self.connected(t)) {
                        self.writes.pop_front();
                        continue;
                    }
                    updated.retain(|d| d.id != device.id);
                    updated.push(device.clone());
                }
                DeviceWrite::Revoke { id } => updated.retain(|d| d.id != *id),
                DeviceWrite::Rollback { .. } => {}
            }
            self.save_secret(DEVICES_KEY, &updated, Call::SaveDevices);
            break;
        }
    }

    pub(super) fn device_written(&mut self, ok: bool) {
        let change = self.writes.pop_front().expect("队首写入已完成");
        if !ok {
            self.notice = Some("无法将已配对手机保存到钥匙串。");
            match change {
                DeviceWrite::Pair {
                    target: Some(t), ..
                } => self.auth_error(&t, "unavailable", "无法保存配对记录"),
                DeviceWrite::Rollback { .. } => {
                    self.notice = Some("配对中断，钥匙串回滚失败，请检查钥匙串权限。")
                }
                _ => {}
            }
        } else {
            match change {
                DeviceWrite::Pair { target, device } => {
                    let delivered = target.is_some_and(|t| {
                        if !self.connected(&t) {
                            return false;
                        }
                        let mut reply = json!({
                            "type":"auth.paired",
                            "device_id":device.id,
                            "device_token":device.token,
                            "host_info":self.host_info(&t.conn_id)
                        });
                        if matches!(t.conn_id, ConnKey::Lan(_)) {
                            reply["cert_fingerprint"] = json!(self.local.fingerprint);
                            self.attach_relay(&t, &mut reply);
                        }
                        self.forward(&t, reply)
                    });
                    if delivered {
                        self.revoke_live_connections(&device.id);
                        let devices = self.devices.as_mut().unwrap();
                        devices.retain(|old| old.id != device.id);
                        devices.push(device);
                    } else {
                        self.writes
                            .push_front(DeviceWrite::Rollback { id: device.id });
                    }
                }
                DeviceWrite::Revoke { id } => {
                    self.revoke_live_connections(&id);
                    self.devices.as_mut().unwrap().retain(|d| d.id != id);
                }
                DeviceWrite::Rollback { .. } => {}
            }
        }
        self.write_next();
        self.render();
    }

    pub(super) fn connection_closed(&mut self, conn: &ConnKey) {
        if let ConnKey::Lan(id) = conn {
            self.local.outgoing.remove(id);
        }
        self.snapshot_waiters
            .retain(|r| &r.target().conn_id != conn);
        for write in &mut self.writes {
            if let DeviceWrite::Pair { target, .. } = write {
                if target.as_ref().is_some_and(|t| &t.conn_id == conn) {
                    *target = None;
                }
            }
        }
        let count = self.local.requests.len();
        self.local.requests.retain(|r| &r.target.conn_id != conn);
        let removed = count != self.local.requests.len();
        if removed {
            self.badge();
        }
        if self.disconnect(conn) || removed {
            self.render();
        }
    }
}
