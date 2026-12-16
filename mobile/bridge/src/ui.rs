use serde_json::{json, Value};

pub(crate) const OPEN_ACTION: &str = "open_pairing";
pub(crate) const GENERATE_ACTION: &str = "generate_pair_code";
pub(crate) const BACK_ACTION: &str = "back_to_devices";
pub(crate) const CLOSE_ACTION: &str = "close_popover";
pub(crate) const PAUSE_ACTION: &str = "pause_relay";
pub(crate) const RECONNECT_ACTION: &str = "reconnect_relay";
pub(crate) const COPY_HOST_ACTION: &str = "copy_host_id";
pub(crate) const CONFIRM_PREFIX: &str = "confirm_revoke:";
pub(crate) const CANCEL_ACTION: &str = "cancel_revoke";
pub(crate) const COPY_ACTION: &str = "copy_pair_link";
pub(crate) const REVOKE_PREFIX: &str = "revoke_device:";
pub(crate) const STATUS_ACTION: &str = "mobile_status";
pub(crate) const SETTINGS_ACTION: &str = "open_settings";

pub(crate) struct Panel<'a> {
    pub status: Status,
    pub host_id: Option<&'a str>,
    pub online_count: usize,
    pub can_pair: bool,
    pub pair: Option<Pair<'a>>,
    pub pairing_open: bool,
    pub confirming: Option<&'a str>,
    pub devices: Vec<Device<'a>>,
    pub notice: Option<&'a str>,
}

pub(crate) struct Pair<'a> {
    pub code: &'a str,
    pub link: &'a str,
    pub png: Option<String>,
    pub seconds: u64,
}

pub(crate) struct Device<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub online: bool,
    pub revoking: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum Status {
    Online,
    Unconfigured,
    InvalidAddress,
    Paused,
    Initializing,
    Reconnecting,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Self::Online => "中继在线",
            Self::Unconfigured => "未配置",
            Self::InvalidAddress => "地址无效",
            Self::Paused => "已暂停",
            Self::Initializing => "等待初始化",
            Self::Reconnecting => "重连中",
        }
    }

    fn tone(self) -> &'static str {
        match self {
            Self::Online => "success",
            Self::InvalidAddress | Self::Reconnecting => "warning",
            _ => "muted",
        }
    }
}

pub(crate) fn countdown(seconds: u64) -> Value {
    json!({
        "kind": "text", "key": "pair-expiry", "style": "mono",
        "value": format!("剩余 {:02}:{:02}", seconds / 60, seconds % 60)
    })
}

impl Panel<'_> {
    fn relay_controls(&self, compact: bool) -> Vec<Value> {
        let mut controls = vec![];
        let active = matches!(self.status, Status::Online | Status::Reconnecting);
        if active {
            controls.push(json!({
                "kind": "button", "label": "暂停", "size": "xs",
                "tone": if compact {"ghost"} else {"secondary"}, "action_id": PAUSE_ACTION
            }));
        }
        if matches!(self.status, Status::Paused) || (!compact && active) {
            controls.push(json!({
                "kind": "button", "label": "重连", "size": "xs",
                "tone": "secondary", "icon": "refresh-cw", "action_id": RECONNECT_ACTION
            }));
        }
        controls
    }

    fn device_rows(&self, compact: bool) -> Vec<Value> {
        let mut rows = vec![
            json!({"kind": "text", "style": if compact {"caption"} else {"label"},
            "value": format!("已配对设备 ({})", self.devices.len())}),
        ];
        if self.devices.is_empty() {
            rows.push(
                json!({"kind": "text", "key": "empty", "value": "尚未配对手机", "tone": "muted"}),
            );
        }
        for device in self
            .devices
            .iter()
            .take(if compact { 4 } else { self.devices.len() })
        {
            let mut children = vec![
                json!({"kind": "icon", "name": "smartphone", "size": 18, "tone": "muted"}),
                json!({"kind": "column", "grow": true, "gap": "none", "children": [
                    {"kind": "text", "value": device.name, "truncate": true},
                    {"kind": "row", "align": "center", "gap": "xs", "children": [
                        {"kind": "dot", "size": 6, "tone": if device.online {"success"} else {"muted"}},
                        {"kind": "text", "style": "caption", "tone": "muted", "value": if device.online {"在线"} else {"离线"}}
                    ]}
                ]}),
            ];
            if !compact {
                rows.push(json!({"kind": "divider"}));
                if self.confirming == Some(device.id) {
                    children.extend([
                        json!({"kind": "text", "key": "revoke-question", "value": format!("确认吊销 {}？", device.name)}),
                        json!({"kind": "button", "label": "取消", "tone": "secondary", "size": "xs", "action_id": CANCEL_ACTION}),
                        json!({"kind": "button", "label": "确认吊销", "size": "xs", "tone": "danger", "action_id": format!("{CONFIRM_PREFIX}{}", device.id)})
                    ]);
                } else {
                    children.push(
                        json!({"kind": "button", "label": if device.revoking {"吊销中"} else {"吊销"},
                        "tone": "ghost", "size": "xs", "icon": "trash-2", "disabled": device.revoking,
                        "action_id": format!("{REVOKE_PREFIX}{}", device.id)}),
                    );
                }
            }
            rows.push(
                json!({"kind": "row", "key": format!("device:{}", device.id), "align": "center",
                "gap": "sm", "wrap": !compact, "children": children}),
            );
        }
        rows
    }

    fn pairing(&self, compact: bool) -> Value {
        let Some(pair) = &self.pair else {
            return json!({
                "kind": "button", "key": "generate", "action_id": GENERATE_ACTION,
                "label": "配对新手机", "icon": "plus", "tone": "primary", "size": "sm"
            });
        };
        let qr = match &pair.png {
            Some(data) => {
                json!({"kind": "image", "key": "pair-qr", "media_type": "image/png", "data_base64": data,
                "alt": "手机配对二维码", "width": 164, "height": 164})
            }
            None => {
                json!({"kind": "text", "tone": "warning", "value": "无法生成二维码，请输入配对码或复制链接。"})
            }
        };
        // 宿主的 mono 样式仅支持小字，给每个大号字符分配相同宽度。
        let digits: Vec<_> = pair
            .code
            .chars()
            .map(|ch| {
                json!({"kind": "box", "width": 17, "align": "center",
                    "children": [{"kind": "text", "style": "heading", "value": ch.to_string()}]})
            })
            .collect();
        let code = json!({"kind": "row", "key": "pair-code", "gap": "none", "wrap": false, "children": digits});
        let expiry = json!({"kind": "row", "gap": "xs", "align": "center", "children": [
            {"kind": "icon", "name": "clock", "tone": "muted", "size": 14}, countdown(pair.seconds)]});
        let copy = json!({"kind": "button", "key": "copy", "label": "复制配对链接", "icon": "copy",
            "action_id": COPY_ACTION, "tone": "primary", "size": "sm", "full_width": compact});
        if compact {
            return json!({"kind": "column", "gap": "md", "children": [
                {"kind": "column", "align": "center", "gap": "sm", "children": [
                    {"kind": "text", "style": "caption", "tone": "muted", "value": "用手机扫码，或输入下方一次性配对码"},
                    qr, code, expiry]},
                {"kind": "divider"}, copy]});
        }
        json!({"kind": "row", "align": "center", "gap": "lg", "children": [qr,
            {"kind": "box", "direction": "column", "grow": true, "min_width": 240, "gap": "sm", "children": [
                {"kind": "text", "style": "title", "value": "扫码配对"},
                {"kind": "text", "style": "caption", "tone": "muted", "value": "用手机扫码或输入配对码，仅可使用一次。"},
                {"kind": "row", "gap": "lg", "align": "center", "children": [code, expiry]},
                {"kind": "row", "gap": "sm", "children": [copy,
                    {"kind": "button", "key": "generate", "action_id": GENERATE_ACTION,
                     "label": "重新生成配对码", "icon": "refresh-cw", "tone": "ghost", "size": "sm"}]},
                {"kind": "collapsible", "key": format!("raw-link-{}", pair.code), "default_open": false,
                    "title": "查看原始配对链接（含访问令牌）",
                    "children": [{"kind": "code", "key": "pair-link", "content": pair.link}]}
            ]}
        ]})
    }

    pub(crate) fn popover(&self) -> Value {
        if self.pairing_open && self.pair.is_some() {
            return json!({"kind": "column", "key": "pairing", "gap": "md", "children": [
                {"kind": "row", "wrap": false, "align": "center", "children": [
                    {"kind": "button", "label": "返回", "icon": "arrow-left", "icon_only": true, "tone": "ghost", "size": "xs", "action_id": BACK_ACTION},
                    {"kind": "text", "style": "label", "value": "配对新手机"}, {"kind": "spacer", "size": "flex"},
                    {"kind": "button", "label": "关闭", "icon": "close", "icon_only": true, "tone": "ghost", "size": "xs", "action_id": CLOSE_ACTION}
                ]}, {"kind": "divider"}, self.pairing(true)]});
        }
        let mut header = vec![
            json!({"kind": "dot", "key": "status-dot", "tone": self.status.tone(), "size": 8}),
            json!({"kind": "text", "key": "relay-status", "style": "label", "value": self.status.label()}),
            json!({"kind": "spacer", "size": "flex"}),
        ];
        header.extend(self.relay_controls(true));
        header.push(json!({"kind": "button", "key": "settings", "label": "手机远控设置", "tooltip": "打开手机远控设置",
            "icon": "settings", "icon_only": true, "tone": "ghost", "size": "xs", "action_id": SETTINGS_ACTION}));
        let mut children = vec![
            json!({"kind": "row", "align": "center", "gap": "sm", "wrap": false, "children": header}),
            json!({"kind": "divider"}),
        ];
        if let Some(notice) = self.notice {
            children.push(json!({"kind": "alert", "message": notice}));
        }
        children.extend(self.device_rows(true));
        if self.can_pair {
            children.extend([
                json!({"kind": "divider"}),
                json!({"kind": "button", "key": "generate", "tone": "primary",
                "icon": "plus", "label": "配对新手机", "full_width": true, "action_id": OPEN_ACTION}),
            ]);
        } else if matches!(self.status, Status::Unconfigured) {
            children.push(json!({"kind": "button", "tone": "secondary", "label": "配置中继", "action_id": SETTINGS_ACTION}));
        }
        json!({"kind": "column", "key": "mobile-status", "gap": "md", "children": children})
    }

    pub(crate) fn settings_section(&self) -> Value {
        let mut host =
            vec![json!({"kind": "text", "style": "caption", "value": "主机 ID", "tone": "muted"})];
        if let Some(id) = self.host_id {
            let short = if id.len() > 12 && id.is_ascii() {
                format!("{}…{}", &id[..8], &id[id.len() - 4..])
            } else {
                id.to_owned()
            };
            host.extend([json!({"kind": "text", "style": "mono", "value": short}),
                json!({"kind": "button", "icon": "copy", "icon_only": true, "label": "复制完整主机 ID", "tooltip": "复制完整主机 ID",
                    "action_id": COPY_HOST_ACTION, "tone": "ghost", "size": "xs"})]);
        } else {
            host.push(json!({"kind": "text", "value": "待初始化", "tone": "muted"}));
        }
        let mut summary = vec![
            json!({"kind": "column", "grow": true, "gap": "xs", "children": [
                {"kind": "row", "align": "center", "gap": "lg", "children": [
                    {"kind": "badge", "key": "relay-status", "label": self.status.label(), "dot": true, "tone": self.status.tone()},
                    {"kind": "text", "key": "online-summary", "value": format!("{} / {} 台设备在线", self.online_count, self.devices.len())}]},
                {"kind": "row", "align": "center", "gap": "sm", "children": host}
            ]}),
        ];
        summary.extend(self.relay_controls(false));
        let mut children = vec![
            json!({"kind": "box", "key": "connection", "direction": "row", "align": "center",
            "border": true, "radius": "lg", "padding": "lg", "gap": "sm", "wrap": true, "children": summary}),
        ];
        if let Some(notice) = self.notice {
            children.push(json!({"kind": "alert", "key": "notice", "message": notice}));
        } else if matches!(self.status, Status::Unconfigured) {
            children.push(json!({"kind": "text", "style": "caption", "tone": "muted", "value": "填写下方中继地址后即可配对。"}));
        }
        if self.can_pair {
            children.push(
                json!({"kind": "box", "key": "pairing", "border": true, "radius": "lg", "padding": "lg",
                "children": [self.pairing(false)]}),
            );
        }
        children.push(
            json!({"kind": "box", "key": "devices", "direction": "column", "border": true, "radius": "lg",
            "gap": "md", "padding": "lg", "children": self.device_rows(false)}),
        );
        json!({"kind": "column", "key": "mobile-bridge", "gap": "md", "children": children})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_surfaces_match_the_v3_ui_schema() {
        let schema = serde_json::from_str(include_str!(
            "../../../schemas/plugin-protocol-v3.schema.json"
        ))
        .unwrap();
        let validator = jsonschema::draft202012::new(&schema).unwrap();
        let empty = Panel {
            status: Status::Unconfigured,
            host_id: None,
            online_count: 0,
            can_pair: false,
            pair: None,
            pairing_open: false,
            confirming: None,
            devices: vec![],
            notice: None,
        };
        let paired = Panel {
            status: Status::Online,
            host_id: Some("mac-123456"),
            online_count: 1,
            can_pair: true,
            pairing_open: true,
            confirming: Some("first"),
            pair: Some(Pair {
                code: "AB321C",
                link: "tether://pair?code=AB321C",
                png: crate::qr::encode("tether://pair?code=AB321C"),
                seconds: 272,
            }),
            devices: vec![
                Device {
                    id: "first",
                    name: "Pixel",
                    online: true,
                    revoking: false,
                },
                Device {
                    id: "second",
                    name: "Galaxy",
                    online: false,
                    revoking: true,
                },
            ],
            notice: Some("无法保存配对记录"),
        };
        for panel in [empty, paired] {
            for (slot, root) in [
                ("popover", panel.popover()),
                ("settings_section", panel.settings_section()),
            ] {
                let frame = json!({"event": "ui.render", "params": {"slot": slot, "root": root}});
                validator.validate(&frame).unwrap();
                serde_json::from_value::<tether_plugins::UiNode>(root).unwrap();
            }
        }
    }
}
