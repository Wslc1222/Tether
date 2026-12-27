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
    json!({"kind":"text","style":"mono","tone":"warning",
        "key":format!("sas-expiry:{}", request.request_id),"value":format!("{seconds} 秒")})
}

fn phone_icon() -> Value {
    json!({"kind":"box","width":29,"height":31,"align":"center","justify":"center",
        "node_style":{"bg":"$tint.soft","radius":9,"inner_highlight":true},
        "children":[{"kind":"icon","name":"smartphone","size":16,"tone":"accent"}]})
}

fn card(key: &str, compact: bool, children: Vec<Value>) -> Value {
    json!({"kind":"box","key":key,"direction":"column","gap":"sm","border":true,
        "node_style":{"bg":"$surface.elevated","elevation":"card",
            "radius":if compact {12} else {14},"padding":if compact {[10,11]} else {[15,17]}},
        "children":children})
}

fn status_style(tone: &str) -> Value {
    let (from, border) = match tone {
        "success" => (
            json!({"light":"#E4F7EC","dark":"#19392F"}),
            json!({"light":"#B4E4CA","dark":"#305E4C"}),
        ),
        "warning" => (
            json!({"light":"#FFF2D9","dark":"#44321D"}),
            json!({"light":"#F4D299","dark":"#775631"}),
        ),
        _ => (json!("$surface.soft"), json!("$border.hairline")),
    };
    json!({"gradient":{"from":from,"to":"$surface.elevated","angle_deg":150},
        "border_width":1,"border_color":border,"elevation":"card"})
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
        json!({"target":"header","action_id":STATUS_ACTION,"count":count,"dot":dot,"tone":tone,"tooltip":tooltip})
    }

    fn relay_controls(&self, compact: bool) -> Vec<Value> {
        let mut controls = vec![];
        let active = matches!(self.status, Status::Online | Status::Reconnecting);
        if active || matches!(self.status, Status::Unconfigured | Status::InvalidAddress) {
            controls.push(json!({"kind":"button","size":"xs","tone":"ghost",
                "label":if active {"暂停"} else {"去配置"},
                "action_id":if active {PAUSE_ACTION} else {SETTINGS_ACTION},
                "node_style":{"padding":[0,4],"text_color":"$accent.text"}}));
        }
        if matches!(self.status, Status::Paused) || (!compact && active) {
            let mut button = json!({"kind":"button","size":"xs","tone":"secondary",
                "label":"重连","action_id":RECONNECT_ACTION});
            if compact {
                button["node_style"] =
                    json!({"padding":[0,4],"bg":"$tint.soft","text_color":"$accent.text"});
            } else {
                button["icon"] = json!("refresh-cw");
            }
            controls.push(button);
        }
        controls
    }

    fn channels(&self) -> Value {
        let lane = |icon, title, tone, label, key, dot, controls: Vec<Value>| {
            let mut header = vec![
                json!({"kind":"icon","name":icon,"size":13,"tone":"muted"}),
                json!({"kind":"text","value":title,"style":"caption","tone":"muted"}),
                json!({"kind":"spacer","size":"flex"}),
            ];
            header.extend(controls);
            json!({"kind":"box","radius":"lg","padding":"sm","gap":"xs","node_style":status_style(tone),"children":[
                {"kind":"box","direction":"row","align":"center","height":23,"gap":"xs","children":header},
                {"kind":"row","align":"center","gap":"xs","wrap":false,"children":[
                    {"kind":"dot","key":dot,"size":6,"tone":tone},
                    {"kind":"text","key":key,"value":label,"style":"label"}
                ]}
            ]})
        };
        json!({"kind":"grid","columns":2,"gap":"sm","children":[
            lane("network","局域网",if self.lan_ready {"success"} else {"muted"},self.lan_status,"lan-status","lan-dot",vec![]),
            lane("globe","云端中继",self.status.tone(),self.status.label(),"relay-status","status-dot",self.relay_controls(true))
        ]})
    }

    fn notices_and_approvals(&self) -> Vec<Value> {
        let relay_notice = match self.status {
            Status::InvalidAddress => {
                Some("请使用 ws:// 或 wss:// 中继根地址，去除路径、账号和查询参数。")
            }
            Status::Reconnecting => Some("中继连接中断，正在重试。"),
            _ => None,
        };
        let mut rows = vec![];
        for message in [self.lan_notice, relay_notice, self.notice]
            .into_iter()
            .flatten()
        {
            rows.push(json!({"kind":"box","direction":"row","align":"center","gap":"sm","padding":"sm",
                "radius":"md","node_style":status_style("warning"),"children":[
                    {"kind":"icon","name":"triangle-alert","tone":"warning","size":14},
                    {"kind":"column","grow":true,"children":[{"kind":"text","style":"caption","tone":"warning","value":message}]}
                ]}));
        }
        for request in self.approvals {
            let id = &request.request_id;
            let label = match request.initiator {
                Initiator::Phone => "请求配对",
                Initiator::Host => "响应邀请",
            };
            let mut style = status_style("warning");
            style["elevation"] = json!("raised");
            rows.push(json!({"kind":"box","key":id,"radius":"lg","padding":"md","gap":"sm","node_style":style,"children":[
                {"kind":"row","align":"center","gap":"xs","wrap":false,"children":[
                    {"kind":"column","grow":true,"children":[{"kind":"text","style":"label","tone":"warning",
                        "value":format!("{label} · {}",request.name),"truncate":true}]},
                    {"kind":"icon","name":"clock","tone":"warning","size":14},sas_countdown(request,self.now)
                ]},
                {"kind":"box","fit_content":true,"radius":"md","border":true,
                    "node_style":{"bg":"$surface.elevated","padding":[5,12],"border_color":{"light":"#F4D299","dark":"#775631"}},
                    "children":[{"kind":"text","style":"heading","value":request.sas.replace('-', " · ")}]},
                {"kind":"text","style":"caption","value":"请核对手机上的确认码，一致后再同意远控。"},
                {"kind":"row","gap":"sm","children":[
                    {"kind":"button","label":"确认码一致，同意","icon":"check","action_id":format!("lan_allow:{id}"),"tone":"primary","size":"sm"},
                    {"kind":"button","label":"拒绝","action_id":format!("lan_deny:{id}"),"tone":"secondary","size":"sm"}
                ]}
            ]}));
        }
        rows
    }

    fn nearby(&self, compact: bool) -> Value {
        let mut rows = vec![json!({"kind":"text","style":"label","value":"附近手机"})];
        // 保留 Bonjour 快照，审批结束后仍在广播的设备会自动重新出现。
        for (id, phone) in self.phones {
            if self
                .approvals
                .iter()
                .any(|request| request.device_id == *id)
            {
                continue;
            }
            if rows.len() > 1 {
                rows.push(json!({"kind":"divider"}));
            }
            rows.push(json!({"kind":"row","align":"center","gap":"sm","wrap":false,"children":[
                phone_icon(),
                {"kind":"column","grow":true,"children":[{"kind":"text","style":"label","value":phone.name,"truncate":true}]},
                {"kind":"button","label":"邀请配对","tone":"ghost","size":"xs","action_id":format!("lan_invite:{id}"),
                    "node_style":{"bg":"$tint.soft","text_color":"$accent.text"}}
            ]}));
        }
        if rows.len() == 1 {
            rows.push(json!({"kind":"text","style":"caption","tone":"muted","value":"在手机上打开配对页，即可发现附近手机。"}));
        }
        if compact {
            json!({"kind":"column","gap":"sm","children":rows})
        } else {
            card("nearby", false, rows)
        }
    }
    fn device_rows(&self, compact: bool) -> Vec<Value> {
        let mut rows = vec![
            json!({"kind": "text", "style": if compact {"caption"} else {"label"},
            "value": format!("已配对设备 ({})", self.devices.len())}),
        ];
        if self.devices.is_empty() {
            rows.push(
                json!({"kind":"box","key":"empty","direction":"row","align":"center","justify":"center","gap":"sm",
                    "radius":"md","padding":"md","node_style":{"bg":"$tint.soft"},"children":[
                        {"kind":"icon","name":"smartphone","size":16,"tone":"muted"},
                        {"kind":"text","value":"尚未配对手机","tone":"muted"}]}),
            );
        }
        for device in self
            .devices
            .iter()
            .take(if compact { 4 } else { self.devices.len() })
        {
            let mut children = vec![
                phone_icon(),
                json!({"kind": "column", "grow": true, "gap": "none", "children": [
                    {"kind": "text", "style":"label", "value": device.name, "truncate": true},
                    {"kind": "row", "align": "center", "gap": "xs", "children": [
                        {"kind": "dot", "size": 6, "tone": if device.online {"success"} else {"muted"}},
                        {"kind": "text", "style": "caption", "tone": "muted", "value": if device.online {"在线"} else {"离线"}}
                    ]}
                ]}),
            ];
            for (active, label, tone) in [
                (device.lan, "局域网", "success"),
                (device.relay, "中继", "accent"),
            ] {
                if active {
                    children.push(json!({"kind":"badge","tone":tone,"label":label}));
                }
            }
            if rows.len() > 1 {
                rows.push(json!({"kind": "divider"}));
            }
            if !compact {
                if !device.updating && self.confirming == Some(device.id) {
                    children.extend([
                        json!({"kind": "text", "key": "revoke-question", "tone":"danger", "value": format!("确认吊销 {}？", device.name)}),
                        json!({"kind": "button", "label": "取消", "tone": "secondary", "size": "xs", "action_id": CANCEL_ACTION}),
                        json!({"kind": "button", "label": "确认吊销", "size": "xs", "tone": "danger", "action_id": format!("{CONFIRM_PREFIX}{}", device.id)})
                    ]);
                } else {
                    children.push(
                        json!({"kind": "button", "label": if device.updating {"更新中"} else {"吊销"},
                        "tone": "ghost", "size": "xs", "icon": "trash-2", "disabled": device.updating,
                        "action_id": format!("{REVOKE_PREFIX}{}", device.id)}),
                    );
                }
            }
            rows.push(
                json!({"kind": "row", "key": format!("device:{}", device.id), "align": "center",
                "gap": "sm", "wrap": !compact, "children": children}),
            );
        }
        if compact && self.devices.len() > 4 {
            rows.push(json!({"kind":"button","size":"sm","tone":"ghost","full_width":true,
                "action_id":SETTINGS_ACTION,"label":format!("在设置中管理全部 {} 台设备 ›",self.devices.len())}));
        }
        rows
    }

    fn pairing(&self, compact: bool) -> Value {
        let pair = self.pair.as_ref();
        let image = match pair.and_then(|p| p.png.as_ref()) {
            Some(data) => {
                json!({"kind":"image","key":"pair-qr","media_type":"image/png","data_base64":data,
                "alt":"手机配对二维码","width":164,"height":164,"radius":"lg"})
            }
            None => json!({"kind":"text","style":"caption",
                "node_style":{"text_color":{"light":"#343741","dark":"#343741"}},
                "value":if pair.is_some() {"二维码不可用，请手动输入配对码"} else if self.pair_expired {"配对码已过期"} else {"请生成配对码"}}),
        };
        let qr = json!({"kind":"box","width":164,"height":164,"align":"center","justify":"center","radius":"lg",
            "node_style":{"bg":{"light":"#FFFFFF","dark":"#FFFFFF"},"elevation":"card"},"children":[image]});
        let digits: Vec<_> = pair.map_or("------", |p| p.code).chars().map(|ch| {
            json!({"kind":"box","width":30,"height":36,"align":"center","justify":"center",
                "node_style":{"gradient":{"from":"$surface.elevated","to":"$tint.soft","angle_deg":90},
                    "border_color":"$border.highlight","border_width":1,"radius":8,"elevation":"card"},
                "children":[{"kind":"text","style":"heading","value":ch.to_string()}]})
        }).collect();
        let justify = if compact { "center" } else { "start" };
        let mut content = vec![];
        if compact {
            content.push(json!({"kind":"column","align":"center","children":[qr]}));
        } else {
            content.push(json!({"kind":"text","style":"title","value":"扫码配对"}));
        }
        content.extend([
            json!({"kind":"row","justify":justify,"children":[
                {"kind":"text","style":"caption","tone":"muted","value":"用手机扫码，或输入下方一次性配对码"}]}),
            json!({"kind":"row","key":"pair-code","node_style":{"gap":5},"justify":justify,"wrap":false,"children":digits}),
            json!({"kind":"row","justify":justify,"align":"center","gap":"xs","wrap":true,"children":[
                {"kind":"icon","name":"clock","tone":"muted","size":14},countdown(pair.map_or(0,|p| p.seconds)),
                {"kind":"button","key":"generate","icon":"refresh-cw","tone":"ghost","size":"xs",
                    "action_id":if compact {REGENERATE_IN_POPOVER_ACTION} else {GENERATE_ACTION},
                    "label":if compact {"重新生成"} else if pair.is_some() || self.pair_expired {"重新生成配对码"} else {"生成配对码"}}
            ]}),
            json!({"kind":"button","key":"copy","label":"复制配对链接","icon":"copy","disabled":pair.is_none(),
                "action_id":COPY_ACTION,"tone":"primary","size":"sm","full_width":compact}),
        ]);
        if compact {
            return json!({"kind":"column","gap":"md","children":content});
        }
        if let Some(pair) = pair {
            content.push(json!({"kind":"collapsible","key":format!("raw-link-{}",pair.code),"default_open":false,
                "title":"查看原始配对链接（含访问令牌）",
                "children":[{"kind":"code","key":"pair-link","content":pair.link}]}));
        }
        json!({"kind":"row","align":"center","gap":"lg","wrap":true,"children":[qr,
            {"kind":"box","grow":true,"min_width":222,"gap":"sm","children":content}]})
    }

    pub(crate) fn popover(&self) -> Value {
        let pairing = self.pairing_open && self.can_pair;
        let mut header = if pairing {
            vec![
                json!({"kind":"button","label":"返回","icon":"arrow-left","icon_only":true,"tone":"ghost","size":"xs","action_id":BACK_ACTION}),
                json!({"kind":"text","style":"label","value":"配对新手机"}),
                json!({"kind":"spacer","size":"flex"}),
            ]
        } else {
            vec![
                json!({"kind":"icon","name":"smartphone","size":16,"tone":"accent"}),
                json!({"kind":"text","style":"label","value":"手机远控"}),
                json!({"kind":"badge","tone":if self.online_count>0 {"success"} else {"muted"},
                    "label":if self.online_count>0 {format!("{} 台在线",self.online_count)} else {"暂无在线".into()}}),
                json!({"kind":"spacer","size":"flex"}),
                json!({"kind":"button","key":"settings","label":"手机远控设置","tooltip":"打开手机远控设置",
                    "icon":"settings","icon_only":true,"tone":"ghost","size":"xs","action_id":SETTINGS_ACTION}),
            ]
        };
        header.push(json!({"kind":"button","label":"关闭","icon":"close","icon_only":true,"tone":"ghost","size":"xs","action_id":CLOSE_ACTION}));
        let mut children = vec![
            json!({"kind":"row","align":"center","gap":"sm","wrap":false,"children":header}),
            json!({"kind":"divider"}),
        ];
        if pairing {
            children.push(self.pairing(true));
        } else {
            children.push(self.channels());
            children.extend(self.notices_and_approvals());
            children.push(card("paired-devices", true, self.device_rows(true)));
            if self.lan_ready {
                children.push(self.nearby(true));
            }
            if self.can_pair {
                children.push(
                    json!({"kind":"button","key":"generate","tone":"primary","icon":"plus",
                    "label":"通过中继扫码配对","full_width":true,"action_id":OPEN_ACTION}),
                );
            } else if matches!(self.status, Status::Unconfigured) {
                children.push(json!({"kind":"button","tone":"secondary","full_width":true,
                    "label":"配置中继（开启外网远控）","action_id":SETTINGS_ACTION}));
            }
        }
        json!({"kind":"column","key":if pairing {"pairing"} else {"mobile-status"},"node_style":{"gap":10},"children":children})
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
            host.extend([json!({"kind":"box","fit_content":true,"node_style":{"padding":[4,7],"radius":6,"bg":"$surface.elevated"},"children":[{"kind":"text","style":"mono","value":short}]}),
                json!({"kind": "button", "icon": "copy", "icon_only": true, "label": "复制完整主机 ID", "tooltip": "复制完整主机 ID",
                    "action_id": COPY_HOST_ACTION, "tone": "ghost", "size": "xs"})]);
        } else {
            host.push(json!({"kind": "text", "value": "待初始化", "tone": "muted"}));
        }
        let mut summary = vec![
            json!({"kind":"badge","key":"relay-status","label":self.status.label(),"dot":true,"tone":self.status.tone()}),
            json!({"kind":"badge","key":"lan-status","label":self.lan_status,"dot":true,"tone":if self.lan_ready {"success"} else {"muted"}}),
            json!({"kind":"text","key":"online-summary","style":"label","value":format!("{} / {} 台设备在线",self.online_count,self.devices.len())}),
            json!({"kind":"spacer","size":"flex"}),
        ];
        summary.extend(self.relay_controls(false));
        let mut connection = card(
            "connection",
            false,
            vec![
                json!({"kind":"row","align":"center","gap":"sm","wrap":true,"children":summary}),
                json!({"kind":"row","align":"center","gap":"sm","children":host}),
            ],
        );
        connection["node_style"]["gradient"] =
            json!({"from":"$tint.soft","to":"$surface.elevated","angle_deg":110});
        let mut children = vec![connection];
        children.extend(self.notices_and_approvals());
        if self.lan_ready {
            children.push(self.nearby(false));
        }
        if self.can_pair {
            children.push(card("pairing", false, vec![self.pairing(false)]));
        } else if matches!(self.status, Status::Unconfigured) {
            children.push(json!({"kind":"text","style":"caption","tone":"muted","value":"如需外网访问，可在下方配置中继。"}));
        }
        children.push(card("devices", false, self.device_rows(false)));
        json!({"kind":"column","key":"mobile-bridge","gap":"md","children":children})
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
