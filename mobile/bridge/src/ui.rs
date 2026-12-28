use crate::{
    bonjour::Phones,
    bridge::pairing::{Initiator, Request},
};
use serde_json::{json, Value};
use tokio::time::Instant;

pub(crate) const OPEN_ACTION: &str = "open_pairing";
pub(crate) const REGENERATE_IN_POPOVER_ACTION: &str = "regenerate_in_popover";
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
    pub lan_status: &'a str,
    pub lan_ready: bool,
    pub lan_notice: Option<&'a str>,
    pub now: Instant,
    pub approvals: &'a [Request],
    pub phones: &'a Phones,
    pub host_id: Option<&'a str>,
    pub online_count: usize,
    pub can_pair: bool,
    pub pair: Option<Pair<'a>>,
    pub pairing_open: bool,
    pub pair_expired: bool,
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
    pub lan: bool,
    pub relay: bool,
    pub updating: bool,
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
            Self::Unconfigured => "中继未配置",
            Self::InvalidAddress => "中继地址无效",
            Self::Paused => "中继已暂停",
            Self::Initializing => "中继等待初始化",
            Self::Reconnecting => "中继重连中",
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

pub(crate) fn sas_countdown(request: &Request, now: Instant) -> Value {
    let seconds = request
        .expires
        .saturating_duration_since(now)
        .as_nanos()
        .div_ceil(1_000_000_000);
    json!({
        "kind": "text", "style": "mono", "tone": "warning",
        "key": format!("sas-expiry:{}", request.request_id),
        "value": format!("{seconds} 秒")
    })
}

fn card_border() -> Value {
    json!({"light": "#00000012", "dark": "#FFFFFF14"})
}

fn semantic_colors(tone: &str) -> (Value, Value, Value) {
    match tone {
        "success" => (
            json!({"light": "#E4F7EC", "dark": "#19392F"}),
            json!({"light": "#B4E4CA", "dark": "#305E4C"}),
            json!({"light": "#24734C", "dark": "#7AC8A0"}),
        ),
        "warning" => (
            json!({"light": "#FFF2D9", "dark": "#3C2C18"}),
            json!({"light": "#F4D299", "dark": "#6E5028"}),
            json!({"light": "#805409", "dark": "#E7B35C"}),
        ),
        "accent" => (
            json!({"light": "#11111113", "dark": "#EEEEEE1C"}),
            json!({"light": "#11111133", "dark": "#EEEEEE42"}),
            json!("$accent.text"),
        ),
        _ => (
            json!("$surface.soft"),
            json!("$border.hairline"),
            json!("$text.secondary"),
        ),
    }
}

fn icon_well(box_size: u32, radius: u32, icon_size: u32) -> Value {
    json!({
        "kind": "box",
        "width": box_size,
        "height": box_size,
        "align": "center",
        "justify": "center",
        "node_style": {
            "bg": "$surface.elevated",
            "border_width": 1,
            "border_color": card_border(),
            "radius": radius,
            "elevation": "card",
            "inner_highlight": true,
            "flex_shrink": 0
        },
        "children": [{"kind": "icon", "name": "smartphone", "size": icon_size, "tone": "accent"}]
    })
}

fn ceramic_card(key: &str, compact: bool, children: Vec<Value>) -> Value {
    json!({
        "kind": "box",
        "key": key,
        "direction": "column",
        "node_style": {
            "bg": "$surface.elevated",
            "border_width": 1,
            "border_color": card_border(),
            "elevation": "card",
            "inner_highlight": true,
            "radius": if compact { 12 } else { 14 },
            "padding": if compact { [10, 11] } else { [14, 15] },
            "gap": if compact { 7 } else { 10 }
        },
        "children": children
    })
}

fn list_card(key: &str, children: Vec<Value>) -> Value {
    json!({
        "kind": "box",
        "key": key,
        "direction": "column",
        "node_style": {
            "bg": "$surface.elevated",
            "border_width": 1,
            "border_color": card_border(),
            "elevation": "card",
            "inner_highlight": true,
            "radius": 14,
            "padding": 6,
            "gap": 2
        },
        "children": children
    })
}

fn pill_badge(key: Option<&str>, label: &str, tone: &str, dot: bool) -> Value {
    let (bg, border, text) = semantic_colors(tone);
    let mut node = json!({
        "kind": "badge",
        "label": label,
        "tone": tone,
        "dot": dot,
        "node_style": {
            "bg": bg,
            "border_width": 1,
            "border_color": border,
            "text_color": text,
            "radius": 999,
            "padding": [0, 8],
            "height": 20
        }
    });
    if let Some(key) = key {
        node["key"] = json!(key);
    }
    node
}

fn status_style(tone: &str, angle_deg: i32, elevation: &str) -> Value {
    let (from, border, _) = semantic_colors(tone);
    json!({
        "gradient": {"from": from, "to": "$surface.elevated", "angle_deg": angle_deg},
        "border_width": 1,
        "border_color": if tone == "muted" { card_border() } else { border },
        "elevation": elevation,
        "inner_highlight": true
    })
}

impl Panel<'_> {
    pub(crate) fn header_badge(&self) -> Value {
        let count = self.approvals.len();
        let (dot, tone, tooltip) = if count > 0 {
            (
                false,
                Some("warning"),
                Some(format!("手机远控 · {count} 个待核对请求")),
            )
        } else if matches!(self.status, Status::InvalidAddress | Status::Reconnecting) {
            (
                true,
                Some("warning"),
                Some(format!("手机远控 · {}", self.status.label())),
            )
        } else if self.online_count > 0 {
            (
                true,
                Some("success"),
                Some(format!("手机远控 · {} 台设备在线", self.online_count)),
            )
        } else {
            (false, None, None)
        };
        json!({
            "target": "header",
            "action_id": STATUS_ACTION,
            "count": count,
            "dot": dot,
            "tone": tone,
            "tooltip": tooltip
        })
    }

    fn relay_controls(&self, compact: bool) -> Vec<Value> {
        let mut controls = vec![];
        let active = matches!(self.status, Status::Online | Status::Reconnecting);
        if active || matches!(self.status, Status::Unconfigured | Status::InvalidAddress) {
            controls.push(json!({
                "kind": "button",
                "size": "xs",
                "tone": "ghost",
                "label": if active { "暂停" } else { "去配置" },
                "action_id": if active { PAUSE_ACTION } else { SETTINGS_ACTION },
                "node_style": if compact {
                    json!({"height": 19, "padding": [0, 5], "radius": 7})
                } else {
                    json!({"radius": 9})
                }
            }));
        }
        if matches!(self.status, Status::Paused) || (!compact && active) {
            let mut button = json!({
                "kind": "button",
                "size": "xs",
                "tone": "secondary",
                "label": "重连",
                "action_id": RECONNECT_ACTION,
                "node_style": if compact {
                    json!({"height": 19, "padding": [0, 5], "radius": 7})
                } else {
                    json!({"radius": 9})
                }
            });
            if !compact {
                button["icon"] = json!("refresh-cw");
            }
            controls.push(button);
        }
        controls
    }

    fn channels(&self) -> Value {
        let lane = |icon, title, tone, label, key, dot, controls: Vec<Value>| {
            let mut header = vec![
                json!({"kind": "icon", "name": icon, "size": 12, "tone": "muted"}),
                json!({"kind": "text", "value": title, "style": "caption", "tone": "muted"}),
                json!({"kind": "spacer", "size": "flex"}),
            ];
            header.extend(controls);
            let mut style = status_style(tone, 155, "card");
            style["radius"] = json!(14);
            style["padding"] = json!([10, 12]);
            style["gap"] = json!(5);
            json!({
                "kind": "box",
                "direction": "column",
                "node_style": style,
                "children": [
                    {
                        "kind": "box",
                        "direction": "row",
                        "align": "center",
                        "node_style": {"height": 20, "gap": 4},
                        "children": header
                    },
                    {
                        "kind": "row",
                        "align": "center",
                        "gap": "xs",
                        "wrap": false,
                        "children": [
                            {"kind": "dot", "key": dot, "size": 6, "tone": tone},
                            {"kind": "text", "key": key, "value": label, "style": "label", "truncate": true}
                        ]
                    }
                ]
            })
        };
        json!({
            "kind": "grid",
            "columns": 2,
            "node_style": {"gap": 9},
            "children": [
                lane("wifi", "局域网", if self.lan_ready { "success" } else { "muted" }, self.lan_status, "lan-status", "lan-dot", vec![]),
                lane("globe", "云端中继", self.status.tone(), self.status.label(), "relay-status", "status-dot", self.relay_controls(true))
            ]
        })
    }

    fn approval_cards(&self) -> Vec<Value> {
        let (_, warn_border, _) = semantic_colors("warning");
        self.approvals
            .iter()
            .map(|request| {
                let id = &request.request_id;
                let label = match request.initiator {
                    Initiator::Phone => "请求配对",
                    Initiator::Host => "响应邀请",
                };
                let mut style = status_style("warning", 150, "raised");
                style["radius"] = json!(14);
                style["padding"] = json!([12, 13]);
                style["gap"] = json!(8);
                json!({
                    "kind": "box",
                    "key": id,
                    "direction": "column",
                    "node_style": style,
                    "children": [
                        {
                            "kind": "row",
                            "align": "center",
                            "gap": "xs",
                            "wrap": false,
                            "children": [
                                {"kind": "icon", "name": "triangle-alert", "tone": "warning", "size": 13},
                                {
                                    "kind": "column",
                                    "grow": true,
                                    "children": [{
                                        "kind": "text",
                                        "style": "label",
                                        "tone": "warning",
                                        "value": format!("{label} · {}", request.name),
                                        "truncate": true
                                    }]
                                },
                                {"kind": "icon", "name": "clock", "tone": "warning", "size": 12},
                                sas_countdown(request, self.now)
                            ]
                        },
                        {
                            "kind": "box",
                            "fit_content": true,
                            "node_style": {
                                "bg": "$surface.elevated",
                                "border_width": 1,
                                "border_color": warn_border,
                                "radius": 9,
                                "padding": [5, 12],
                                "elevation": "card",
                                "inner_highlight": true
                            },
                            "children": [{
                                "kind": "text",
                                "style": "heading",
                                "value": request.sas.replace('-', " · ")
                            }]
                        },
                        {
                            "kind": "text",
                            "style": "caption",
                            "value": "请核对手机屏幕上的确认码，完全一致后再同意远控。"
                        },
                        {
                            "kind": "row",
                            "node_style": {"gap": 6},
                            "wrap": false,
                            "children": [
                                {
                                    "kind": "column",
                                    "grow": true,
                                    "children": [{
                                        "kind": "button",
                                        "label": "确认一致，同意",
                                        "icon": "check",
                                        "action_id": format!("lan_allow:{id}"),
                                        "tone": "primary",
                                        "size": "sm",
                                        "full_width": true,
                                        "node_style": {"radius": 9}
                                    }]
                                },
                                {
                                    "kind": "button",
                                    "label": "拒绝",
                                    "action_id": format!("lan_deny:{id}"),
                                    "tone": "secondary",
                                    "size": "sm",
                                    "node_style": {"radius": 9}
                                }
                            ]
                        }
                    ]
                })
            })
            .collect()
    }

    fn notice_banners(&self) -> Vec<Value> {
        let relay_notice = match self.status {
            Status::InvalidAddress => {
                Some("请使用 ws:// 或 wss:// 中继根地址，去除路径、账号和查询参数。")
            }
            Status::Reconnecting => Some("中继连接中断，正在重试。"),
            _ => None,
        };
        [self.lan_notice, relay_notice, self.notice]
            .into_iter()
            .flatten()
            .map(|message| {
                let mut style = status_style("warning", 155, "card");
                style["radius"] = json!(12);
                style["padding"] = json!([9, 11]);
                style["gap"] = json!(8);
                json!({
                    "kind": "box",
                    "direction": "row",
                    "align": "center",
                    "node_style": style,
                    "children": [
                        {"kind": "icon", "name": "triangle-alert", "tone": "warning", "size": 14},
                        {
                            "kind": "column",
                            "grow": true,
                            "children": [{"kind": "text", "style": "caption", "tone": "warning", "value": message}]
                        }
                    ]
                })
            })
            .collect()
    }

    fn nearby(&self, compact: bool) -> Value {
        // 保留 Bonjour 快照，审批结束后仍在广播的设备会自动重新出现。
        let candidates: Vec<_> = self
            .phones
            .iter()
            .filter(|(id, _)| !self.approvals.iter().any(|request| request.device_id == **id))
            .collect();
        if compact {
            if candidates.is_empty() {
                return json!({
                    "kind": "box",
                    "key": "nearby",
                    "direction": "row",
                    "align": "center",
                    "node_style": {
                        "bg": "$surface.elevated",
                        "border_width": 1,
                        "border_color": card_border(),
                        "elevation": "card",
                        "inner_highlight": true,
                        "radius": 12,
                        "padding": [9, 11],
                        "gap": 8
                    },
                    "children": [
                        {"kind": "text", "style": "caption", "tone": "muted", "value": "在手机上打开配对页，即可发现附近手机。"}
                    ]
                });
            }
            if candidates.len() == 1 {
                let (id, phone) = candidates[0];
                return json!({
                    "kind": "box",
                    "key": "nearby",
                    "direction": "row",
                    "align": "center",
                    "justify": "between",
                    "node_style": {
                        "bg": "$surface.elevated",
                        "border_width": 1,
                        "border_color": card_border(),
                        "elevation": "card",
                        "inner_highlight": true,
                        "radius": 12,
                        "padding": [8, 11],
                        "gap": 8
                    },
                    "children": [
                        {
                            "kind": "column",
                            "grow": true,
                            "children": [{
                                "kind": "text",
                                "style": "caption",
                                "value": format!("附近发现：{}", phone.name),
                                "truncate": true
                            }]
                        },
                        {
                            "kind": "button",
                            "label": "邀请配对",
                            "tone": "secondary",
                            "size": "xs",
                            "action_id": format!("lan_invite:{id}"),
                            "node_style": {"radius": 8}
                        }
                    ]
                });
            }
        }

        let mut rows = vec![json!({
            "kind": "box",
            "direction": "row",
            "align": "center",
            "node_style": {"padding": [4, 7, 3, 7]},
            "children": [{
                "kind": "text",
                "style": if compact { "caption" } else { "label" },
                "value": if candidates.is_empty() {
                    "附近手机".to_owned()
                } else {
                    format!("附近发现 ({})", candidates.len())
                }
            }]
        })];
        for (index, (id, phone)) in candidates.into_iter().enumerate() {
            if index > 0 {
                rows.push(json!({"kind": "divider"}));
            }
            rows.push(json!({
                "kind": "box",
                "direction": "row",
                "align": "center",
                "node_style": {
                    "radius": 9,
                    "padding": [6, 8],
                    "gap": 8,
                    "hover": {"bg": "$tint.soft"}
                },
                "children": [
                    icon_well(26, 8, 13),
                    {
                        "kind": "column",
                        "grow": true,
                        "children": [{"kind": "text", "style": "label", "value": phone.name, "truncate": true}]
                    },
                    {
                        "kind": "button",
                        "label": "邀请配对",
                        "tone": "secondary",
                        "size": "xs",
                        "action_id": format!("lan_invite:{id}"),
                        "node_style": {"radius": 8}
                    }
                ]
            }));
        }
        if rows.len() == 1 {
            rows.push(json!({
                "kind": "box",
                "direction": "row",
                "align": "center",
                "node_style": {"padding": [4, 7, 6, 7]},
                "children": [{
                    "kind": "text",
                    "style": "caption",
                    "tone": "muted",
                    "value": "在手机上打开配对页，即可发现附近手机。"
                }]
            }));
        }
        list_card("nearby", rows)
    }

    fn device_rows(&self, compact: bool) -> Vec<Value> {
        let mut rows = vec![json!({
            "kind": "box",
            "direction": "row",
            "align": "center",
            "node_style": {"padding": [4, 7, 3, 7]},
            "children": [{
                "kind": "text",
                "style": if compact { "caption" } else { "label" },
                "value": format!("已配对设备 ({})", self.devices.len())
            }]
        })];
        if self.devices.is_empty() {
            rows.push(json!({
                "kind": "box",
                "key": "empty",
                "direction": "row",
                "align": "center",
                "justify": "center",
                "node_style": {
                    "bg": "$tint.soft",
                    "radius": 10,
                    "padding": [12, 12],
                    "gap": 8,
                    "margin": [2, 2, 2, 2]
                },
                "children": [
                    {"kind": "icon", "name": "smartphone", "size": 15, "tone": "muted"},
                    {"kind": "text", "style": "caption", "value": "尚未配对手机", "tone": "muted"}
                ]
            }));
        }
        let visible_devices: Vec<_> = self
            .devices
            .iter()
            .take(if compact { 4 } else { self.devices.len() })
            .collect();
        for (index, device) in visible_devices.into_iter().enumerate() {
            if index > 0 {
                rows.push(json!({"kind": "divider"}));
            }
            let mut children = vec![
                icon_well(26, 8, 13),
                json!({
                    "kind": "column",
                    "grow": true,
                    "node_style": {"gap": 1},
                    "children": [
                        {"kind": "text", "style": "label", "value": device.name, "truncate": true},
                        {
                            "kind": "row",
                            "align": "center",
                            "node_style": {"gap": 4},
                            "children": [
                                {"kind": "dot", "size": 6, "tone": if device.online { "success" } else { "muted" }},
                                {"kind": "text", "style": "caption", "tone": "muted", "value": if device.online { "在线" } else { "离线" }}
                            ]
                        }
                    ]
                }),
            ];
            let mut badges = vec![];
            for (active, label, tone) in [
                (device.lan, "局域网", "success"),
                (device.relay, "中继", "accent"),
            ] {
                if active {
                    badges.push(pill_badge(None, label, tone, false));
                }
            }
            if !badges.is_empty() {
                children.push(json!({
                    "kind": "row",
                    "align": "center",
                    "node_style": {"gap": 4},
                    "wrap": false,
                    "children": badges
                }));
            }
            if !compact {
                if !device.updating && self.confirming == Some(device.id) {
                    children.extend([
                        json!({"kind": "text", "key": "revoke-question", "style": "caption", "tone": "danger", "value": format!("确认吊销 {}？", device.name)}),
                        json!({"kind": "button", "label": "取消", "tone": "secondary", "size": "xs", "action_id": CANCEL_ACTION, "node_style": {"radius": 8}}),
                        json!({"kind": "button", "label": "确认吊销", "size": "xs", "tone": "danger", "action_id": format!("{CONFIRM_PREFIX}{}", device.id), "node_style": {"radius": 8}})
                    ]);
                } else {
                    children.push(json!({
                        "kind": "button",
                        "label": if device.updating { "更新中" } else { "吊销" },
                        "tone": "ghost",
                        "size": "xs",
                        "icon": "trash-2",
                        "disabled": device.updating,
                        "action_id": format!("{REVOKE_PREFIX}{}", device.id),
                        "node_style": {"radius": 8}
                    }));
                }
            }
            rows.push(json!({
                "kind": "box",
                "key": format!("device:{}", device.id),
                "direction": "row",
                "align": "center",
                "wrap": !compact,
                "node_style": {
                    "radius": 9,
                    "padding": [6, 8],
                    "gap": 8,
                    "min_height": 40,
                    "hover": {"bg": "$tint.soft"}
                },
                "children": children
            }));
        }
        if compact && self.devices.len() > 4 {
            rows.push(json!({
                "kind": "button",
                "size": "sm",
                "tone": "ghost",
                "full_width": true,
                "action_id": SETTINGS_ACTION,
                "label": format!("在设置中管理全部 {} 台设备 ›", self.devices.len()),
                "node_style": {"radius": 9}
            }));
        }
        rows
    }

    fn pairing(&self, compact: bool) -> Value {
        let pair = self.pair.as_ref();
        let (_, warn_border, _) = semantic_colors("warning");
        let image = match pair.and_then(|p| p.png.as_ref()) {
            Some(data) => json!({
                "kind": "image",
                "key": "pair-qr",
                "media_type": "image/png",
                "data_base64": data,
                "alt": "手机配对二维码",
                "width": 148,
                "height": 148,
                "radius": "md"
            }),
            None => json!({
                "kind": "text",
                "style": "caption",
                "align": "center",
                "node_style": {"text_color": {"light": "#343741", "dark": "#343741"}, "padding": [0, 8]},
                "value": if pair.is_some() {
                    "二维码不可用，请手动输入配对码"
                } else if self.pair_expired {
                    "配对码已过期"
                } else {
                    "请生成配对码"
                }
            }),
        };
        let qr = json!({
            "kind": "box",
            "width": 164,
            "height": 164,
            "align": "center",
            "justify": "center",
            "node_style": {
                "bg": {"light": "#FFFFFF", "dark": "#FFFFFF"},
                "border_width": 1,
                "border_color": "$border.hairline",
                "radius": 14,
                "padding": 8,
                "elevation": "card",
                "inner_highlight": true,
                "flex_shrink": 0
            },
            "children": [image]
        });
        let digit_border = if self.pair_expired && pair.is_none() {
            warn_border
        } else {
            card_border()
        };
        let digits: Vec<_> = pair
            .map_or("------", |p| p.code)
            .chars()
            .map(|ch| {
                json!({
                    "kind": "box",
                    "width": 30,
                    "height": 36,
                    "align": "center",
                    "justify": "center",
                    "node_style": {
                        "gradient": {"from": "$surface.elevated", "to": "$tint.soft", "angle_deg": 90},
                        "border_color": digit_border,
                        "border_width": 1,
                        "radius": 9,
                        "elevation": "card",
                        "inner_highlight": true
                    },
                    "children": [{
                        "kind": "text",
                        "style": "heading",
                        "tone": if pair.is_some() { "default" } else { "muted" },
                        "value": ch.to_string()
                    }]
                })
            })
            .collect();
        let justify = if compact { "center" } else { "start" };
        let mut content = vec![];
        if compact {
            content.push(json!({"kind": "column", "align": "center", "children": [qr]}));
        } else {
            content.push(json!({"kind": "text", "style": "title", "value": "扫码配对"}));
        }
        content.extend([
            json!({
                "kind": "row",
                "justify": justify,
                "children": [{
                    "kind": "text",
                    "style": "caption",
                    "tone": "muted",
                    "value": "手机扫码或输入下方 6 位一次性配对码"
                }]
            }),
            json!({
                "kind": "row",
                "key": "pair-code",
                "node_style": {"gap": 6},
                "justify": justify,
                "wrap": false,
                "children": digits
            }),
            json!({
                "kind": "row",
                "justify": justify,
                "align": "center",
                "node_style": {"gap": 6},
                "wrap": true,
                "children": [
                    {"kind": "icon", "name": "clock", "tone": if self.pair_expired && pair.is_none() { "warning" } else { "muted" }, "size": 12},
                    countdown(pair.map_or(0, |p| p.seconds)),
                    {
                        "kind": "button",
                        "key": "generate",
                        "icon": "refresh-cw",
                        "tone": "ghost",
                        "size": "xs",
                        "action_id": if compact { REGENERATE_IN_POPOVER_ACTION } else { GENERATE_ACTION },
                        "label": if compact {
                            "重新生成"
                        } else if pair.is_some() || self.pair_expired {
                            "重新生成配对码"
                        } else {
                            "生成配对码"
                        },
                        "node_style": {"radius": 8}
                    }
                ]
            }),
            json!({
                "kind": "button",
                "key": "copy",
                "label": "复制配对链接",
                "icon": "copy",
                "disabled": pair.is_none(),
                "action_id": COPY_ACTION,
                "tone": "primary",
                "size": "sm",
                "full_width": compact,
                "node_style": {"radius": 9}
            }),
        ]);
        if compact {
            let mut card = ceramic_card("pairing-hero", false, content);
            card["node_style"]["gap"] = json!(11);
            return card;
        }
        if let Some(pair) = pair {
            content.push(json!({
                "kind": "collapsible",
                "key": format!("raw-link-{}", pair.code),
                "default_open": false,
                "title": "查看原始配对链接（含访问令牌）",
                "children": [{"kind": "code", "key": "pair-link", "content": pair.link}]
            }));
        }
        json!({
            "kind": "row",
            "align": "center",
            "gap": "lg",
            "wrap": true,
            "children": [
                qr,
                {"kind": "box", "grow": true, "min_width": 222, "gap": "sm", "children": content}
            ]
        })
    }

    pub(crate) fn popover(&self) -> Value {
        let pairing = self.pairing_open && self.can_pair;
        let mut header = if pairing {
            vec![
                json!({
                    "kind": "button",
                    "label": "返回",
                    "icon": "arrow-left",
                    "icon_only": true,
                    "tone": "secondary",
                    "size": "sm",
                    "action_id": BACK_ACTION,
                    "node_style": {"width": 27, "height": 27, "radius": 9}
                }),
                json!({"kind": "text", "style": "label", "value": "扫码配对新手机"}),
                json!({"kind": "spacer", "size": "flex"}),
            ]
        } else {
            let online_label = if self.online_count > 0 {
                format!("{} 台在线", self.online_count)
            } else {
                "暂无在线".into()
            };
            vec![
                icon_well(30, 10, 15),
                json!({"kind": "text", "style": "label", "value": "手机远控"}),
                pill_badge(
                    None,
                    &online_label,
                    if self.online_count > 0 {
                        "success"
                    } else {
                        "muted"
                    },
                    self.online_count > 0,
                ),
                json!({"kind": "spacer", "size": "flex"}),
                json!({
                    "kind": "button",
                    "key": "settings",
                    "label": "手机远控设置",
                    "tooltip": "打开手机远控设置",
                    "icon": "settings",
                    "icon_only": true,
                    "tone": "ghost",
                    "size": "sm",
                    "action_id": SETTINGS_ACTION,
                    "node_style": {"width": 27, "height": 27, "radius": 9}
                }),
            ]
        };
        header.push(json!({
            "kind": "button",
            "label": "关闭",
            "icon": "close",
            "icon_only": true,
            "tone": "ghost",
            "size": "sm",
            "action_id": CLOSE_ACTION,
            "node_style": {"width": 27, "height": 27, "radius": 9}
        }));
        let mut children = vec![json!({
            "kind": "box",
            "direction": "row",
            "align": "center",
            "wrap": false,
            "node_style": {"min_height": 34, "padding": [0, 2, 2, 2], "gap": 8},
            "children": header
        })];
        if pairing {
            children.push(self.pairing(true));
        } else {
            children.extend(self.approval_cards());
            children.push(self.channels());
            children.extend(self.notice_banners());
            children.push(list_card("paired-devices", self.device_rows(true)));
            if self.lan_ready {
                children.push(self.nearby(true));
            }
            if self.can_pair {
                children.push(json!({
                    "kind": "button",
                    "key": "generate",
                    "tone": "primary",
                    "icon": "plus",
                    "label": "通过中继扫码配对",
                    "full_width": true,
                    "action_id": OPEN_ACTION,
                    "node_style": {"radius": 9}
                }));
            } else if matches!(self.status, Status::Unconfigured) {
                children.push(json!({
                    "kind": "button",
                    "tone": "secondary",
                    "full_width": true,
                    "label": "配置中继（开启外网远控）",
                    "action_id": SETTINGS_ACTION,
                    "node_style": {"radius": 9}
                }));
            }
        }
        json!({
            "kind": "column",
            "key": if pairing { "pairing" } else { "mobile-status" },
            "node_style": {"gap": 10},
            "children": children
        })
    }

    pub(crate) fn settings_section(&self) -> Value {
        let mut host = vec![json!({"kind": "text", "style": "caption", "value": "主机 ID", "tone": "muted"})];
        if let Some(id) = self.host_id {
            let short = if id.len() > 12 && id.is_ascii() {
                format!("{}…{}", &id[..8], &id[id.len() - 4..])
            } else {
                id.to_owned()
            };
            host.extend([
                json!({
                    "kind": "box",
                    "fit_content": true,
                    "node_style": {
                        "padding": [4, 8],
                        "radius": 8,
                        "bg": "$surface.soft",
                        "border_width": 1,
                        "border_color": "$border.hairline"
                    },
                    "children": [{"kind": "text", "style": "mono", "value": short}]
                }),
                json!({
                    "kind": "button",
                    "icon": "copy",
                    "icon_only": true,
                    "label": "复制完整主机 ID",
                    "tooltip": "复制完整主机 ID",
                    "action_id": COPY_HOST_ACTION,
                    "tone": "ghost",
                    "size": "xs",
                    "node_style": {"radius": 8}
                }),
            ]);
        } else {
            host.push(json!({"kind": "text", "style": "caption", "value": "待初始化", "tone": "muted"}));
        }
        let mut summary = vec![
            pill_badge(
                Some("relay-status"),
                self.status.label(),
                self.status.tone(),
                true,
            ),
            pill_badge(
                Some("lan-status"),
                self.lan_status,
                if self.lan_ready { "success" } else { "muted" },
                true,
            ),
            json!({
                "kind": "text",
                "key": "online-summary",
                "style": "label",
                "value": format!("{} / {} 台设备在线", self.online_count, self.devices.len())
            }),
            json!({"kind": "spacer", "size": "flex"}),
        ];
        summary.extend(self.relay_controls(false));
        let mut connection = ceramic_card(
            "connection",
            false,
            vec![
                json!({"kind": "row", "align": "center", "gap": "sm", "wrap": true, "children": summary}),
                json!({"kind": "row", "align": "center", "gap": "sm", "children": host}),
            ],
        );
        connection["node_style"]["gradient"] =
            json!({"from": "$tint.soft", "to": "$surface.elevated", "angle_deg": 115});
        let mut children = vec![connection];
        children.extend(self.approval_cards());
        children.extend(self.notice_banners());
        if self.lan_ready {
            children.push(self.nearby(false));
        }
        if self.can_pair {
            children.push(ceramic_card("pairing", false, vec![self.pairing(false)]));
        } else if matches!(self.status, Status::Unconfigured) {
            children.push(json!({
                "kind": "text",
                "style": "caption",
                "tone": "muted",
                "value": "如需外网访问，可在下方配置中继。"
            }));
        }
        children.push(list_card("devices", self.device_rows(false)));
        json!({
            "kind": "column",
            "key": "mobile-bridge",
            "gap": "md",
            "children": children
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema_validator() -> jsonschema::Validator {
        let schema = serde_json::from_str(include_str!(
            "../../../schemas/plugin-protocol-v3.schema.json"
        ))
        .unwrap();
        jsonschema::draft202012::new(&schema).unwrap()
    }

    fn validate_both_surfaces(validator: &jsonschema::Validator, panel: &Panel<'_>) -> (Value, Value) {
        let popover = panel.popover();
        let settings = panel.settings_section();
        for (slot, root) in [("popover", &popover), ("settings_section", &settings)] {
            let frame = json!({"event": "ui.render", "params": {"slot": slot, "root": root}});
            validator.validate(&frame).unwrap();
            serde_json::from_value::<tether_plugins::UiNode>(root.clone()).unwrap();
        }
        (popover, settings)
    }

    #[test]
    fn both_surfaces_match_the_v3_ui_schema() {
        let validator = schema_validator();
        let phones = Phones::from([(
            "test".into(),
            crate::bonjour::Phone {
                name: "测试手机".into(),
                addr: "192.168.1.2:1234".parse().unwrap(),
            },
        )]);
        let empty = Panel {
            lan_status: "局域网已关闭",
            lan_ready: false,
            lan_notice: Some("钥匙串不可用"),
            now: Instant::now(),
            approvals: &[],
            pair_expired: false,
            phones: &Phones::new(),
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
            lan_status: "局域网直连可用",
            lan_ready: true,
            lan_notice: None,
            now: Instant::now(),
            approvals: &[],
            pair_expired: false,
            phones: &phones,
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
                    lan: true,
                    relay: true,
                    updating: false,
                },
                Device {
                    id: "second",
                    name: "Galaxy",
                    online: false,
                    lan: false,
                    relay: false,
                    updating: true,
                },
            ],
            notice: Some("无法保存配对记录"),
        };
        let (empty_pop, empty_settings) = validate_both_surfaces(&validator, &empty);
        assert_eq!(empty_pop["children"][0]["kind"], "box");
        assert_ne!(empty_pop["children"][1]["kind"], "divider");
        assert!(empty_settings.to_string().contains("尚未配对手机"));

        let (pair_pop, pair_settings) = validate_both_surfaces(&validator, &paired);
        let pair_pop_str = pair_pop.to_string();
        assert!(pair_pop_str.contains("pair-expiry"));
        assert!(pair_pop_str.contains("pair-qr"));
        assert!(pair_pop_str.contains("AB321C") || pair_pop_str.contains("\"A\"") && pair_pop_str.contains("\"C\""));
        assert!(!pair_pop_str.contains(SETTINGS_ACTION));
        let pair_settings_str = pair_settings.to_string();
        assert!(pair_settings_str.contains("pair-expiry"));
        assert!(pair_settings_str.contains("revoke-question"));
    }

    #[test]
    fn qr_unavailable_and_expired_fallbacks_validate_schema() {
        let validator = schema_validator();
        let unavailable = Panel {
            lan_status: "局域网直连可用",
            lan_ready: true,
            lan_notice: None,
            now: Instant::now(),
            approvals: &[],
            pair_expired: false,
            phones: &Phones::new(),
            status: Status::Online,
            host_id: Some("mac-123456"),
            online_count: 0,
            can_pair: true,
            pairing_open: true,
            confirming: None,
            pair: Some(Pair {
                code: "987654",
                link: "tether://pair?code=987654",
                png: None,
                seconds: 120,
            }),
            devices: vec![],
            notice: None,
        };
        let (pop, settings) = validate_both_surfaces(&validator, &unavailable);
        for tree in [pop, settings] {
            let s = tree.to_string();
            assert!(s.contains("二维码不可用，请手动输入配对码"));
            assert!(s.contains("pair-expiry"));
            assert!(!s.contains("pair-qr"));
        }

        let expired = Panel {
            lan_status: "局域网直连可用",
            lan_ready: true,
            lan_notice: None,
            now: Instant::now(),
            approvals: &[],
            pair_expired: true,
            phones: &Phones::new(),
            status: Status::Online,
            host_id: Some("mac-123456"),
            online_count: 0,
            can_pair: true,
            pairing_open: true,
            confirming: None,
            pair: None,
            devices: vec![],
            notice: None,
        };
        let (pop, settings) = validate_both_surfaces(&validator, &expired);
        for tree in [pop, settings] {
            let s = tree.to_string();
            assert!(s.contains("配对码已过期"));
            assert!(s.contains("pair-expiry"));
            assert!(s.contains("剩余 00:00"));
            assert!(s.contains("\"disabled\":true"));
            assert!(!s.contains("pair-qr"));
        }
    }
}
