use serde_json::{json, Value};

pub(crate) const GENERATE_ACTION: &str = "generate_pair_code";
pub(crate) const COPY_ACTION: &str = "copy_pair_link";
pub(crate) const REVOKE_PREFIX: &str = "revoke_device:";
pub(crate) const STATUS_ACTION: &str = "mobile_status";
pub(crate) const SETTINGS_ACTION: &str = "open_settings";

pub(crate) struct Panel<'a> {
    pub status: Status,
    pub host_id: Option<&'a str>,
    pub online_count: usize,
    pub can_pair: bool,
    pub pair: Option<(&'a str, &'a str)>,
    pub devices: Vec<Device<'a>>,
    pub notice: Option<&'a str>,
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

impl Panel<'_> {
    pub(crate) fn popover(&self) -> Value {
        let summary = match (self.status, self.online_count) {
            (Status::Unconfigured, _) => "在设置中配置中继".into(),
            (_, 0) => "暂无在线手机".into(),
            (_, 1) => match self.devices.iter().find(|device| device.online) {
                Some(device) => format!("1 台手机在线 · {}", device.name),
                None => "1 台手机在线".into(),
            },
            (_, count) => format!("{count} 台手机在线"),
        };
        json!({
            "kind": "column", "key": "mobile-status", "gap": "xs",
            "children": [
                {
                    "kind": "row", "align": "center", "gap": "sm", "wrap": false,
                    "children": [
                        {"kind": "dot", "key": "status-dot", "tone": self.status.tone(), "size": 7},
                        {"kind": "text", "key": "relay-status", "value": self.status.label()},
                        {"kind": "spacer", "size": "flex"},
                        {
                            "kind": "button", "key": "settings", "label": "设置与配对",
                            "tooltip": "打开设置与配对", "icon": "settings", "icon_only": true,
                            "tone": "ghost", "size": "xs", "action_id": SETTINGS_ACTION
                        }
                    ]
                },
                {
                    "kind": "text", "key": "online-summary", "value": summary,
                    "style": "caption", "tone": "muted", "truncate": true
                }
            ]
        })
    }

    pub(crate) fn settings_section(&self) -> Value {
        let mut children = vec![json!({
            "kind": "key_value", "key": "connection",
            "items": [
                {"key": "中继状态", "value": self.status.label(), "tone": self.status.tone()},
                {"key": "主机 ID", "value": self.host_id.unwrap_or("待初始化"), "mono": true},
                {"key": "在线手机", "value": self.online_count.to_string()}
            ]
        })];
        if let Some(notice) = self.notice {
            children.push(json!({"kind": "alert", "key": "notice", "message": notice}));
        } else if let Some(hint) = match self.status {
            Status::Unconfigured => Some("填写中继地址后即可配对。"),
            Status::Paused => Some("开启自动连接中继后即可配对。"),
            _ => None,
        } {
            children.push(json!({
                "kind": "text", "key": "configure", "style": "caption", "tone": "muted",
                "value": hint
            }));
        }

        let mut pairing = vec![json!({
            "kind": "button", "key": "generate",
            "label": if self.pair.is_some() {"重新生成配对码"} else {"生成一次性配对码"},
            "action_id": GENERATE_ACTION, "tone": "primary", "size": "sm", "disabled": !self.can_pair
        })];
        if let Some((code, link)) = self.pair {
            pairing.extend([
                json!({
                    "kind": "key_value", "key": "pair-code",
                    "items": [{"key": "配对码", "value": code, "mono": true}]
                }),
                json!({"kind": "code", "key": "pair-link", "content": link}),
                json!({
                    "kind": "button", "key": "copy", "label": "复制配对链接",
                    "action_id": COPY_ACTION, "tone": "secondary", "icon": "copy", "size": "sm"
                }),
                json!({
                    "kind": "text", "key": "pair-expiry", "style": "caption", "tone": "muted",
                    "value": "配对码生成后 5 分钟内有效，仅可使用一次。"
                }),
            ]);
        }
        children.push(json!({
            "kind": "section", "key": "pairing", "title": "配对手机", "children": pairing
        }));

        let mut devices: Vec<_> = self
            .devices
            .iter()
            .map(|device| {
                json!({
                    "kind": "row", "key": format!("device:{}", device.id),
                    "align": "center", "justify": "between", "wrap": false,
                    "children": [
                        {
                            "kind": "column", "grow": true, "gap": "xs",
                            "children": [
                                {"kind": "text", "value": device.name, "truncate": true},
                                {
                                    "kind": "text", "style": "caption",
                                    "value": if device.online {"在线"} else {"离线"},
                                    "tone": if device.online {"success"} else {"muted"}
                                }
                            ]
                        },
                        {
                            "kind": "button", "label": if device.revoking {"吊销中"} else {"吊销"},
                            "action_id": format!("{REVOKE_PREFIX}{}", device.id),
                            "icon": "trash-2", "tone": "danger", "size": "xs", "disabled": device.revoking
                        }
                    ]
                })
            })
            .collect();
        if devices.is_empty() {
            devices.push(json!({
                "kind": "text", "key": "empty", "value": "尚未配对手机", "tone": "muted"
            }));
        }
        children.push(json!({
            "kind": "section", "key": "devices", "title": "已配对手机", "children": devices
        }));

        json!({"kind": "column", "key": "mobile-bridge", "gap": "lg", "children": children})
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
            devices: vec![],
            notice: None,
        };
        let paired = Panel {
            status: Status::Online,
            host_id: Some("mac-123456"),
            online_count: 1,
            can_pair: true,
            pair: Some(("AB321C", "tether://pair?code=AB321C")),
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
