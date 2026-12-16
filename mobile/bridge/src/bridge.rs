mod legacy;
mod surface;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    process::Command,
    time::Duration,
};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::{
    sync::mpsc,
    task::{JoinHandle, JoinSet},
    time::Instant,
};
use url::Url;

use crate::{
    auth::{self, Device, Identity, PairCode},
    feed::Feed,
    relay,
    snapshot::{SessionListParams, Snapshot, SnapshotMode, QUERIES},
    ui::{self, Status},
    upload::Upload,
    wire::{Error, Frame, Id},
};

const IDENTITY_KEY: &str = "host_identity";
const DEVICES_KEY: &str = "paired_devices";
const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const SLOTS: [&str; 2] = ["popover", "settings_section"];

#[derive(Default, Deserialize)]
#[serde(default)]
struct Settings {
    relay_url: String,
    relay_access_token: String,
    host_name: String,
    auto_connect: Option<bool>,
}

#[derive(Deserialize)]
struct Init {
    data_dir: PathBuf,
    settings: Settings,
    snapshot: Value,
    host_version: String,
}

#[derive(Deserialize)]
struct SettingsUpdate {
    settings: Settings,
}

#[derive(Deserialize)]
struct UiAction {
    action_id: String,
}

#[derive(Deserialize)]
struct SlotState {
    slot: String,
    visible: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum MobileFrame {
    #[serde(rename = "auth.pair")]
    Pair {
        pair_code: String,
        device_id: String,
        device_name: String,
    },
    #[serde(rename = "auth.hello")]
    Hello {
        device_id: String,
        device_token: String,
        #[serde(default)]
        since_seq: u64,
        #[serde(default)]
        stream_id: Option<String>,
        #[serde(default)]
        snapshot_mode: Option<SnapshotMode>,
        #[serde(default)]
        capabilities: Option<Vec<String>>,
    },
    #[serde(rename = "auth.probe")]
    Probe {
        device_id: String,
        device_token: String,
    },
    #[serde(rename = "rpc.req")]
    Rpc {
        id: Id,
        method: String,
        #[serde(default)]
        params: Value,
    },
}

#[derive(Clone)]
pub(crate) struct Target {
    conn_id: String,
    socket: u64,
    session_gen: u64,
}

enum DeviceWrite {
    Pair { target: Target, device: Device },
    Revoke { id: String },
}

impl DeviceWrite {
    fn id(&self) -> &str {
        match self {
            Self::Pair { device, .. } => &device.id,
            Self::Revoke { id } => id,
        }
    }
}

enum SnapshotReply {
    Hello {
        target: Target,
        device_id: String,
        since_seq: u64,
        stream_id: Option<String>,
        supports_bots: bool,
        mode: SnapshotMode,
    },
    Rpc {
        target: Target,
        id: Id,
        mode: SnapshotMode,
    },
}

impl SnapshotReply {
    fn target(&self) -> &Target {
        match self {
            Self::Hello { target, .. } | Self::Rpc { target, .. } => target,
        }
    }
}

enum Call {
    Mount {
        target: Target,
        request: std::sync::Arc<surface::Request>,
    },
    NavigateSettings,
    Clipboard(&'static str),
    LoadIdentity,
    SaveIdentity(Identity),
    LoadDevices,
    SaveDevices(DeviceWrite),
    Snapshot {
        method: &'static str,
        after: u64,
    },
    Mobile {
        target: Target,
        id: Id,
        method: String,
    },
}

type Uploads = JoinSet<(Target, Id, Result<Value, Error>)>;

pub(crate) struct Bridge {
    pub outbox: Vec<Frame>,
    pub relay_events: mpsc::Receiver<relay::Event>,
    pub uploads: Uploads,
    settings: Settings,
    data_dir: PathBuf,
    host_version: String,
    default_name: String,
    os_version: String,
    initialized: bool,
    snapshot: Snapshot,
    feed: Feed,
    snapshot_queries: usize,
    snapshot_waiters: Vec<SnapshotReply>,
    next_call: u64,
    pending: BTreeMap<u64, (Instant, Call)>,
    identity: Option<Identity>,
    devices: Option<Vec<Device>>,
    saving_device: Option<String>,
    pair: Option<PairCode>,
    pairing_open: bool,
    confirming: Option<String>,
    paused: bool,
    notice: Option<&'static str>,
    relay_config: Option<relay::Config>,
    relay_task: Option<JoinHandle<()>>,
    outgoing: Option<mpsc::Sender<Value>>,
    socket: u64,
    session_gen: u64,
    authenticated: HashMap<String, String>,
    surfaces: HashMap<String, surface::Surface>,
}

impl Default for Bridge {
    fn default() -> Self {
        let os_version = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| format!("macOS {}", String::from_utf8_lossy(&output.stdout).trim()))
            .unwrap_or_else(|| std::env::consts::OS.into());
        Self {
            outbox: Vec::new(),
            relay_events: mpsc::channel(1).1,
            uploads: JoinSet::new(),
            settings: Settings::default(),
            data_dir: PathBuf::new(),
            host_version: env!("CARGO_PKG_VERSION").into(),
            default_name: rustix::system::uname()
                .nodename()
                .to_string_lossy()
                .into_owned(),
            os_version,
            initialized: false,
            snapshot: Snapshot::default(),
            feed: Feed::default(),
            snapshot_queries: 0,
            snapshot_waiters: Vec::new(),
            next_call: 0,
            pending: BTreeMap::new(),
            identity: None,
            devices: None,
            saving_device: None,
            pair: None,
            pairing_open: false,
            confirming: None,
            paused: false,
            notice: None,
            relay_config: None,
            relay_task: None,
            outgoing: None,
            socket: 0,
            session_gen: 0,
            authenticated: HashMap::new(),
            surfaces: HashMap::new(),
        }
    }
}

impl Bridge {
    fn call(&mut self, method: &str, params: Value, call: Call) {
        self.next_call += 1;
        self.pending
            .insert(self.next_call, (Instant::now() + RPC_TIMEOUT, call));
        self.outbox.push(Frame::Request {
            id: Id::String(format!("mobile-bridge-{}", self.next_call)),
            method: method.into(),
            params,
        });
    }

    fn load_secret(&mut self, key: &str, call: Call) {
        self.call("app.secrets_get", json!({"key": key}), call);
    }

    fn save_secret(&mut self, key: &str, value: &impl Serialize, call: Call) {
        let value = serde_json::to_string(value).expect("Keychain record serializes to JSON");
        self.call("app.secrets_set", json!({"key": key, "value": value}), call);
    }

    pub(crate) fn host_frame(&mut self, frame: Frame) -> bool {
        match frame {
            Frame::Event { event, params } => return self.host_event(event, params),
            Frame::Request { id, .. } => self.outbox.push(Frame::Response {
                id,
                ok: false,
                result: None,
                error: Some(Error::new("not_found", "手机远控未提供此宿主 RPC")),
            }),
            Frame::Response {
                id: Id::String(id),
                ok,
                result,
                error,
            } => {
                if let Some(id) = id
                    .strip_prefix("mobile-bridge-")
                    .and_then(|id| id.parse().ok())
                {
                    if let Some((_, call)) = self.pending.remove(&id) {
                        let result = if ok {
                            Ok(result.unwrap_or(Value::Null))
                        } else {
                            Err(error
                                .unwrap_or_else(|| Error::new("internal_error", "宿主 RPC 失败")))
                        };
                        self.call_finished(call, result);
                    }
                }
            }
            Frame::Response { .. } => {}
        }
        false
    }

    fn host_event(&mut self, event: String, params: Value) -> bool {
        match event.as_str() {
            "host.init" if !self.initialized => {
                if let Ok(init) = serde_json::from_value::<Init>(params) {
                    self.initialized = true;
                    self.data_dir = init.data_dir;
                    self.host_version = init.host_version;
                    self.paused = !init.settings.auto_connect.unwrap_or(true);
                    self.settings = init.settings;
                    self.snapshot.initialize(init.snapshot);
                    self.load_secret(IDENTITY_KEY, Call::LoadIdentity);
                    self.load_secret(DEVICES_KEY, Call::LoadDevices);
                    self.refresh_snapshot(None);
                    self.render();
                }
            }
            "settings.updated" => {
                if let Ok(update) = serde_json::from_value::<SettingsUpdate>(params) {
                    if self.settings.auto_connect != update.settings.auto_connect {
                        self.paused = !update.settings.auto_connect.unwrap_or(true);
                    }
                    self.settings = update.settings;
                    self.update_relay();
                    self.render();
                }
            }
            "ui.action" => {
                if let Ok(action) = serde_json::from_value::<UiAction>(params) {
                    self.ui_action(&action.action_id);
                }
            }
            "ui.slot_state" => {
                if let Ok(state) = serde_json::from_value::<SlotState>(params) {
                    if !state.visible {
                        match state.slot.as_str() {
                            "popover" => self.pairing_open = false,
                            "settings_section" => self.confirming = None,
                            _ => {}
                        }
                    }
                    if state.visible && SLOTS.contains(&state.slot.as_str()) {
                        self.render_slots(&[state.slot.as_str()]);
                    }
                }
            }
            "host.shutdown" => return true,
            "plugins.view_updated"
            | "plugins.view_patched"
            | "plugins.surface_event"
            | "plugins.webview_event" => self.live_plugin_event(event, params),
            _ if event.starts_with("core.")
                || event.starts_with("bots.")
                || event == "plugins.changed" =>
            {
                let list_changed = self.snapshot.apply_event(&event, &params);
                self.publish_event(event, params);
                if list_changed {
                    self.publish_event(
                        "mobile.summary_updated".into(),
                        json!(self.snapshot.summary()),
                    );
                }
            }
            _ => {}
        }
        false
    }

    fn publish_event(&mut self, event: String, data: Value) {
        let event = self.feed.push(event, data);
        // 正文增量等通用事件仍只广播一次。两种协议共用同一个 Feed 序号。
        let convert = event.event.starts_with("bots.") || event.data.get("session").is_some();
        let (legacy_ids, current_ids) = self
            .authenticated
            .keys()
            .partition(|id| convert && !self.surfaces[*id].supports_bots);
        let broadcast = |ids: Vec<&String>| {
            (!ids.is_empty())
                .then(|| json!({"type":"relay.broadcast","conn_ids":ids,"payload":event}))
        };
        let current = broadcast(current_ids);
        let legacy = broadcast(legacy_ids);
        if let Some(frame) = current {
            self.send(frame);
        }
        if let Some(mut frame) = legacy {
            legacy::event(&mut frame["payload"]);
            self.send(frame);
        }
    }

    fn call_finished(&mut self, call: Call, reply: Result<Value, Error>) {
        match call {
            Call::Mount { target, request } => self.mount_finished(target, request, reply),
            Call::Clipboard(message) => {
                let toast = if reply.is_ok() {
                    json!({"message":message,"tone":"success"})
                } else {
                    json!({"message":"复制失败，请重试","tone":"warning"})
                };
                self.outbox.push(Frame::event("app.toast", toast));
            }
            Call::NavigateSettings => {
                if reply.is_ok() {
                    self.outbox
                        .push(Frame::event("app.dismiss_popover", json!({})));
                }
            }
            Call::LoadIdentity => match read_secret(reply) {
                Ok(Some(identity)) => {
                    self.identity = Some(identity);
                    self.update_relay();
                    self.render();
                }
                Ok(None) => match Identity::generate() {
                    Ok(identity) => self.save_secret(
                        IDENTITY_KEY,
                        &identity,
                        Call::SaveIdentity(identity.clone()),
                    ),
                    Err(_) => self.show_notice("无法生成主机身份。"),
                },
                Err(()) => self.show_notice("无法从钥匙串读取主机身份。"),
            },
            Call::SaveIdentity(identity) => {
                if reply.is_ok() {
                    self.identity = Some(identity);
                    self.update_relay();
                    self.render();
                } else {
                    self.show_notice("无法将主机身份保存到钥匙串。");
                }
            }
            Call::LoadDevices => match read_secret::<Vec<Device>>(reply) {
                Ok(devices) => {
                    self.devices = Some(devices.unwrap_or_default());
                    self.update_relay();
                    self.render();
                }
                Err(()) => self.show_notice("无法从钥匙串读取已配对手机。"),
            },
            Call::SaveDevices(change) => {
                self.saving_device = None;
                if reply.is_ok() {
                    self.revoke_live_connections(change.id());
                    let devices = self
                        .devices
                        .as_mut()
                        .expect("devices loaded before pairing");
                    devices.retain(|device| device.id != change.id());
                    if let DeviceWrite::Pair { target, device } = change {
                        self.forward(
                            &target,
                            json!({
                                "type":"auth.paired", "device_id": device.id,
                                "device_token": device.token, "host_info": self.host_info()
                            }),
                        );
                        self.devices.as_mut().unwrap().push(device);
                    }
                } else {
                    if let DeviceWrite::Pair { target, .. } = change {
                        self.auth_error(&target, "unavailable", "无法保存配对记录");
                    }
                    self.notice = Some("无法将已配对手机保存到钥匙串。");
                }
                self.render();
            }
            Call::Snapshot { method, after } => {
                if let Ok(value) = reply {
                    self.snapshot.apply_query(method, value);
                    for event in self.feed.after(after) {
                        if Snapshot::affected_query(&event.event) == Some(method) {
                            self.snapshot.replay_query_event(&event.event, &event.data);
                        }
                    }
                }
                self.snapshot_queries -= 1;
                if self.snapshot_queries == 0 {
                    for reply in std::mem::take(&mut self.snapshot_waiters) {
                        self.answer_snapshot(reply);
                    }
                }
            }
            Call::Mobile { target, id, method } => {
                if method == "core.set_permission_mode" {
                    if let Ok(result) = &reply {
                        self.snapshot.apply_query(&method, result.clone());
                    }
                }
                if self.is_authenticated(&target) {
                    self.mobile_result(&target, id, &method, reply);
                }
            }
        }
    }

    fn refresh_snapshot(&mut self, reply: Option<SnapshotReply>) {
        if let Some(reply) = reply {
            self.snapshot_waiters.push(reply);
        }
        if self.snapshot_queries > 0 {
            return;
        }
        self.snapshot_queries = QUERIES.len();
        let after = self.feed.latest();
        for &method in QUERIES {
            self.call(method, json!({}), Call::Snapshot { method, after });
        }
    }

    fn answer_snapshot(&mut self, reply: SnapshotReply) {
        match reply {
            SnapshotReply::Hello {
                target,
                device_id,
                since_seq,
                stream_id,
                supports_bots,
                mode,
            } => {
                if self.outgoing.is_none()
                    || target.socket != self.socket
                    || !self
                        .devices
                        .as_ref()
                        .is_some_and(|devices| devices.iter().any(|device| device.id == device_id))
                    || self.saving_device.as_deref() == Some(device_id.as_str())
                {
                    return;
                }
                let mut response = json!({
                    "type": "auth.ok",
                    "host_info": self.host_info(),
                    "latest_seq": self.feed.latest(),
                    "stream_id": self.feed.stream_id(),
                    "snapshot": self.snapshot.value(mode),
                    "missed_events": self.feed.missed(since_seq, stream_id.as_deref())
                });
                if !supports_bots {
                    legacy::result("mobile.get_snapshot", &mut response["snapshot"]);
                    for frame in response["missed_events"].as_array_mut().unwrap() {
                        legacy::event(frame);
                    }
                }
                if self.forward(&target, response) {
                    self.authenticate_surface(target.conn_id, device_id, supports_bots);
                    self.render();
                }
            }
            SnapshotReply::Rpc { target, id, mode } => {
                if self.is_authenticated(&target) {
                    let mut snapshot = self.snapshot.value(mode);
                    snapshot["host_info"] = self.host_info();
                    snapshot["latest_seq"] = json!(self.feed.latest());
                    snapshot["stream_id"] = json!(self.feed.stream_id());
                    self.mobile_result(&target, id, "mobile.get_snapshot", Ok(snapshot));
                }
            }
        }
    }

    fn update_relay(&mut self) {
        let config = if !self.paused && self.devices.is_some() {
            self.identity.as_ref().and_then(|identity| {
                Some(relay::Config {
                    url: relay::parse_url(&self.settings.relay_url)?,
                    host_id: identity.host_id.clone(),
                    host_key: identity.host_key.clone(),
                    access: self.settings.relay_access_token.clone(),
                })
            })
        } else {
            None
        };
        if config == self.relay_config {
            return;
        }
        if let Some(task) = self.relay_task.take() {
            task.abort();
        }
        self.clear_socket();
        self.pair = None;
        self.relay_config = config.clone();
        self.relay_task = config.map(|config| {
            let (sender, receiver) = mpsc::channel(8);
            self.relay_events = receiver;
            tokio::spawn(relay::run(config, sender))
        });
        if self.relay_task.is_none() {
            self.relay_events = mpsc::channel(1).1;
        }
    }

    fn clear_socket(&mut self) {
        self.outgoing = None;
        self.pairing_open = false;
        for conn in self.surfaces.keys().cloned().collect::<Vec<_>>() {
            self.disconnect(&conn);
        }
        self.authenticated.clear();
        self.snapshot_waiters.clear();
    }

    pub(crate) fn relay_event(&mut self, event: relay::Event) {
        match event {
            relay::Event::Ready { outgoing } => {
                self.clear_socket();
                self.socket += 1;
                self.outgoing = Some(outgoing);
                self.render();
            }
            relay::Event::Disconnected => {
                self.clear_socket();
                self.render();
            }
            relay::Event::ClientDisconnected { conn_id } => {
                self.snapshot_waiters
                    .retain(|reply| reply.target().conn_id != conn_id);
                if self.disconnect(&conn_id) {
                    self.render();
                }
            }
            relay::Event::Forward { conn_id, payload } => {
                if self.outgoing.is_some() {
                    let target = self.target(conn_id);
                    self.mobile_frame(target, payload);
                }
            }
        }
    }

    fn mobile_frame(&mut self, target: Target, payload: Value) {
        match serde_json::from_value::<MobileFrame>(payload) {
            Ok(MobileFrame::Pair {
                pair_code,
                device_id,
                device_name,
            }) => {
                self.pair_device(target, &pair_code, device_id, device_name);
            }
            Ok(MobileFrame::Hello {
                device_id,
                device_token,
                since_seq,
                stream_id,
                snapshot_mode,
                capabilities,
            }) => {
                self.snapshot_waiters.retain(|reply| {
                    !matches!(reply, SnapshotReply::Hello { target: queued, .. } if queued.conn_id == target.conn_id)
                });
                if self.disconnect(&target.conn_id) {
                    self.render();
                }
                if self.valid_device_token(&device_id, &device_token) {
                    self.refresh_snapshot(Some(SnapshotReply::Hello {
                        target,
                        device_id,
                        since_seq,
                        stream_id,
                        supports_bots: capabilities
                            .is_some_and(|items| items.iter().any(|item| item == "bots")),
                        mode: snapshot_mode.unwrap_or_default(),
                    }));
                } else {
                    self.auth_error(&target, "invalid_device_token", "手机令牌无效或已被吊销");
                }
            }
            Ok(MobileFrame::Probe {
                device_id,
                device_token,
            }) => {
                if self.valid_device_token(&device_id, &device_token) {
                    self.forward(&target, self.snapshot.probe(self.host_info()));
                } else {
                    self.auth_error(&target, "invalid_device_token", "手机令牌无效或已被吊销");
                }
            }
            Ok(MobileFrame::Rpc { id, method, params }) => {
                self.mobile_rpc(target, id, method, params)
            }
            Err(_) => self.auth_error(&target, "invalid_frame", "手机请求格式无效"),
        }
    }

    fn valid_device_token(&self, device_id: &str, device_token: &str) -> bool {
        self.saving_device.as_deref() != Some(device_id)
            && self.devices.as_ref().is_some_and(|devices| {
                devices
                    .iter()
                    .any(|device| device.authenticates(device_id, device_token))
            })
    }

    fn pair_device(&mut self, target: Target, code: &str, id: String, name: String) {
        if id.is_empty()
            || id.len() > 128
            || id.chars().any(char::is_control)
            || name.trim().is_empty()
            || name.len() > 256
            || name.chars().any(char::is_control)
        {
            self.auth_error(&target, "invalid_params", "手机 ID 或名称无效");
            return;
        }
        if self.saving_device.is_some() {
            self.auth_error(&target, "unavailable", "手机配对记录正在更新");
            return;
        }
        if !PairCode::consume(&mut self.pair, code, Instant::now()) {
            self.auth_error(&target, "invalid_pair_code", "配对码无效或已过期");
            return;
        }
        let Ok(token) = auth::token() else {
            self.auth_error(&target, "unavailable", "无法生成手机令牌");
            self.render();
            return;
        };
        self.apply_device_change(DeviceWrite::Pair {
            target,
            device: Device { id, name, token },
        });
    }

    fn apply_device_change(&mut self, change: DeviceWrite) {
        let Some(mut updated) = self.devices.clone() else {
            return;
        };
        updated.retain(|device| device.id != change.id());
        if let DeviceWrite::Pair { device, .. } = &change {
            updated.push(device.clone());
        }
        self.pairing_open = false;
        self.confirming = None;
        self.notice = None;
        self.saving_device = Some(change.id().into());
        self.save_secret(DEVICES_KEY, &updated, Call::SaveDevices(change));
        self.render();
    }

    fn revoke_live_connections(&mut self, device_id: &str) {
        self.snapshot_waiters.retain(
            |reply| !matches!(reply, SnapshotReply::Hello { device_id: id, .. } if id == device_id),
        );
        let connections = self
            .authenticated
            .iter()
            .filter_map(|(conn_id, id)| (id == device_id).then_some(conn_id.clone()))
            .collect::<Vec<_>>();
        for conn_id in connections {
            let target = self.target(conn_id);
            self.disconnect(&target.conn_id);
            self.auth_error(&target, "invalid_device_token", "手机令牌已被吊销");
        }
    }

    fn mobile_rpc(&mut self, target: Target, id: Id, method: String, mut params: Value) {
        if !self.is_authenticated(&target) {
            self.rpc_result(
                &target,
                id,
                Err(Error::new("unauthorized", "请先验证手机身份")),
            );
            return;
        }
        let method = if method == "brains.list" {
            "bots.list".to_owned()
        } else {
            method
        };
        match method.as_str() {
            "mobile.get_snapshot" => {
                #[derive(Deserialize)]
                struct Params {
                    mode: Option<SnapshotMode>,
                }
                match serde_json::from_value::<Option<Params>>(params) {
                    Ok(params) => self.refresh_snapshot(Some(SnapshotReply::Rpc {
                        target,
                        id,
                        mode: params.and_then(|params| params.mode).unwrap_or_default(),
                    })),
                    Err(_) => self.rpc_result(
                        &target,
                        id,
                        Err(Error::new("invalid_params", "快照模式无效")),
                    ),
                }
            }
            "mobile.list_sessions" => {
                let reply = serde_json::from_value::<Option<SessionListParams>>(params)
                    .map(|params| self.snapshot.list_sessions(params.unwrap_or_default()))
                    .map_err(|_| Error::new("invalid_params", "会话列表参数无效"));
                self.mobile_result(&target, id, &method, reply);
            }
            "mobile.ping" => {
                let reply = params["ts"]
                    .as_u64()
                    .map(|ts| json!({"ts": ts, "host_ts": relay::timestamp_ms()}))
                    .ok_or_else(|| Error::new("invalid_params", "缺少有效的 ts"));
                self.rpc_result(&target, id, reply);
            }
            "mobile.upload_image" => match serde_json::from_value::<Upload>(params) {
                Ok(upload) => {
                    let data_dir = self.data_dir.clone();
                    self.uploads
                        .spawn_blocking(move || (target, id, upload.save(&data_dir)));
                }
                Err(_) => self.rpc_result(
                    &target,
                    id,
                    Err(Error::new("invalid_params", "图片参数无效")),
                ),
            },
            _ if method.starts_with("plugins.") && !params.is_object() => self.rpc_result(
                &target,
                id,
                Err(Error::new("invalid_params", "插件 RPC 需要对象参数")),
            ),
            "plugins.set_slot_visible" | "plugins.webview_activate" => {
                self.mount(target, id, &method, params)
            }
            _ if method.starts_with("core.")
                || matches!(
                    method.as_str(),
                    "bots.list"
                        | "plugins.list"
                        | "plugins.get_views"
                        | "plugins.dispatch_action"
                        | "plugins.respond_dialog"
                        | "plugins.set_context"
                        | "plugins.read_local_image"
                        | "plugins.webview_init"
                        | "plugins.webview_rpc"
                        | "plugins.read_asset"
                ) =>
            {
                if let Some(fields) = params.as_object_mut() {
                    match method.as_str() {
                        "plugins.webview_rpc"
                        | "plugins.dispatch_action"
                        | "plugins.respond_dialog" => {
                            fields.insert("surface_id".into(), json!(target.surface_id()));
                        }
                        "core.create_session" => {
                            fields
                                .entry("origin")
                                .or_insert_with(|| json!({"type": "bot", "bot_id": "mobile"}));
                        }
                        "core.send_prompt" | "core.submit_follow_up" => {
                            fields.entry("sender").or_insert_with(|| json!("mobile"));
                        }
                        _ => {}
                    }
                }
                self.call(
                    &method,
                    params,
                    Call::Mobile {
                        target,
                        id,
                        method: method.clone(),
                    },
                );
            }
            _ => self.rpc_result(
                &target,
                id,
                Err(Error::new("not_found", "手机端不支持此 RPC 方法")),
            ),
        }
    }

    pub(crate) fn upload_result(&mut self, target: Target, id: Id, result: Result<Value, Error>) {
        if self.is_authenticated(&target) {
            self.rpc_result(&target, id, result);
        }
    }

    fn is_authenticated(&self, target: &Target) -> bool {
        self.outgoing.is_some()
            && self.socket == target.socket
            && self
                .surfaces
                .get(&target.conn_id)
                .is_some_and(|s| s.session_gen == target.session_gen)
            && self
                .authenticated
                .get(&target.conn_id)
                .is_some_and(|id| Some(id) != self.saving_device.as_ref())
    }

    fn send(&mut self, frame: Value) -> bool {
        let Some(outgoing) = &self.outgoing else {
            return false;
        };
        if outgoing.try_send(frame).is_ok() {
            true
        } else {
            self.clear_socket();
            self.render();
            false
        }
    }

    fn forward(&mut self, target: &Target, payload: Value) -> bool {
        target.socket == self.socket
            && self.send(json!({
                "type": "relay.forward", "conn_id": target.conn_id, "payload": payload
            }))
    }

    fn mobile_result(
        &mut self,
        target: &Target,
        id: Id,
        method: &str,
        mut result: Result<Value, Error>,
    ) {
        if !self.surfaces[&target.conn_id].supports_bots {
            if let Ok(value) = &mut result {
                legacy::result(method, value);
            }
        }
        self.rpc_result(target, id, result);
    }

    fn rpc_result(&mut self, target: &Target, id: Id, result: Result<Value, Error>) {
        let response = match result {
            Ok(result) => json!({"type": "rpc.res", "id": id, "ok": true, "result": result}),
            Err(error) => json!({"type": "rpc.res", "id": id, "ok": false, "error": error}),
        };
        self.forward(target, response);
    }

    fn auth_error(&mut self, target: &Target, code: &str, message: &str) {
        self.forward(
            target,
            json!({"type": "auth.error", "code": code, "message": message}),
        );
    }

    fn ui_action(&mut self, action: &str) {
        match action {
            ui::STATUS_ACTION | ui::BACK_ACTION => {
                self.pairing_open = false;
                self.render();
            }
            ui::CLOSE_ACTION => self
                .outbox
                .push(Frame::event("app.dismiss_popover", json!({}))),
            ui::SETTINGS_ACTION => self.call(
                "app.navigate",
                json!({"view":"settings","plugin_id":"mobile-bridge"}),
                Call::NavigateSettings,
            ),
            ui::PAUSE_ACTION | ui::RECONNECT_ACTION => {
                self.paused = action == ui::PAUSE_ACTION;
                if !self.paused {
                    self.relay_config = None;
                }
                self.update_relay();
                self.render();
            }
            ui::OPEN_ACTION | ui::GENERATE_ACTION
                if self.outgoing.is_some() && self.saving_device.is_none() =>
            {
                self.pairing_open = action == ui::OPEN_ACTION;
                let now = Instant::now();
                if !self.pairing_open
                    || self
                        .pair
                        .as_ref()
                        .is_none_or(|pair| pair.live(now).is_none())
                {
                    let Ok(pair) = PairCode::generate(now) else {
                        self.show_notice("无法生成一次性配对码。");
                        return;
                    };
                    self.pair = Some(pair);
                    self.notice = None;
                }
                self.render();
            }
            ui::COPY_ACTION => {
                if let Some((_, link, _)) = self.pair_link() {
                    self.call(
                        "app.clipboard_write",
                        json!({"text":link.as_str()}),
                        Call::Clipboard("配对链接已复制"),
                    );
                }
            }
            ui::COPY_HOST_ACTION => {
                if let Some(identity) = &self.identity {
                    self.call(
                        "app.clipboard_write",
                        json!({"text":identity.host_id}),
                        Call::Clipboard("主机 ID 已复制"),
                    );
                }
            }
            ui::CANCEL_ACTION => {
                self.confirming = None;
                self.render_slots(&["settings_section"]);
            }
            _ if self.saving_device.is_none() => {
                if let Some(id) = action.strip_prefix(ui::REVOKE_PREFIX) {
                    if self
                        .devices
                        .as_ref()
                        .is_some_and(|devices| devices.iter().any(|device| device.id == id))
                    {
                        self.confirming = Some(id.to_owned());
                        self.render_slots(&["settings_section"]);
                    }
                } else if let Some(id) = action.strip_prefix(ui::CONFIRM_PREFIX) {
                    if self.confirming.as_deref() == Some(id) {
                        self.apply_device_change(DeviceWrite::Revoke { id: id.into() });
                    }
                }
            }
            _ => {}
        }
    }

    fn pair_link(&self) -> Option<(&str, Url, u64)> {
        let now = Instant::now();
        let pair = self.pair.as_ref()?;
        let code = pair.live(now)?;
        let config = self.relay_config.as_ref()?;
        let mut url = Url::parse("tether://pair").unwrap();
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("relay", config.url.as_str().trim_end_matches('/'))
                .append_pair("host_id", &config.host_id)
                .append_pair("code", code)
                .append_pair("name", self.host_name());
            if !config.access.is_empty() {
                query.append_pair("access", &config.access);
            }
        }
        Some((code, url, pair.remaining(now)))
    }

    fn host_name(&self) -> &str {
        let configured = self.settings.host_name.trim();
        if configured.is_empty() {
            &self.default_name
        } else {
            configured
        }
    }

    fn host_info(&self) -> Value {
        json!({
            "host_id": self.identity.as_ref().map(|identity| &identity.host_id),
            "host_name": self.host_name(),
            "os_version": self.os_version,
            "tether_version": self.host_version,
            "transport": "自建中继"
        })
    }

    fn render_slots(&mut self, slots: &[&str]) {
        let online: HashSet<_> = self.authenticated.values().map(String::as_str).collect();
        let status = if self.outgoing.is_some() {
            Status::Online
        } else if self.settings.relay_url.trim().is_empty() {
            Status::Unconfigured
        } else if relay::parse_url(&self.settings.relay_url).is_none() {
            Status::InvalidAddress
        } else if self.paused {
            Status::Paused
        } else if self.relay_config.is_none() {
            Status::Initializing
        } else {
            Status::Reconnecting
        };
        let pair = self.pair_link();
        let mut panel = ui::Panel {
            status,
            host_id: self
                .identity
                .as_ref()
                .map(|identity| identity.host_id.as_str()),
            online_count: online.len(),
            can_pair: self.outgoing.is_some() && self.saving_device.is_none(),
            pairing_open: self.pairing_open,
            confirming: self.confirming.as_deref(),
            pair: pair.as_ref().map(|(code, link, seconds)| ui::Pair {
                code,
                link: link.as_str(),
                png: crate::qr::encode(link.as_str()),
                seconds: *seconds,
            }),
            devices: self
                .devices
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|device| ui::Device {
                    id: &device.id,
                    name: &device.name,
                    online: online.contains(device.id.as_str()),
                    revoking: self.saving_device.as_deref() == Some(device.id.as_str()),
                })
                .collect(),
            notice: self.notice.or_else(|| {
                matches!(status, Status::InvalidAddress)
                    .then_some("请输入有效的 wss:// 或 ws:// 中继根地址。")
            }),
        };
        panel.devices.sort_by_key(|device| !device.online);
        let frames: Vec<_> = slots
            .iter()
            .map(|slot| {
                let root = match *slot {
                    "popover" => panel.popover(),
                    "settings_section" => panel.settings_section(),
                    _ => unreachable!("render_slots requires a declared slot"),
                };
                Frame::event("ui.render", json!({"slot": slot, "root": root}))
            })
            .collect();
        self.outbox.extend(frames);
    }

    fn show_notice(&mut self, notice: &'static str) {
        self.notice = Some(notice);
        self.render();
    }

    fn render(&mut self) {
        self.render_slots(&SLOTS);
    }

    pub(crate) fn tick(&mut self) {
        let now = Instant::now();
        if let Some(pair) = &self.pair {
            let seconds = pair.remaining(now);
            if seconds == 0 {
                self.pair = None;
                self.pairing_open = false;
                self.render();
            } else if self.outgoing.is_some() && self.saving_device.is_none() {
                for slot in SLOTS {
                    if slot == "popover" && !self.pairing_open {
                        continue;
                    }
                    self.outbox.push(Frame::event(
                        "ui.render_patch",
                        json!({
                            "slot":slot,"key":"pair-expiry","node":ui::countdown(seconds)
                        }),
                    ));
                }
            }
        }
        while let Some(entry) = self.pending.first_entry() {
            if entry.get().0 > now {
                break;
            }
            let (_, call) = entry.remove();
            self.call_finished(call, Err(Error::new("timeout", "宿主 RPC 超时")));
        }
    }
}

fn read_secret<T: DeserializeOwned>(reply: Result<Value, Error>) -> Result<Option<T>, ()> {
    #[derive(Deserialize)]
    struct Secret {
        value: Option<String>,
    }
    let Secret { value } = serde_json::from_value(reply.map_err(|_| ())?).map_err(|_| ())?;
    value
        .map(|value| serde_json::from_str(&value).map_err(|_| ()))
        .transpose()
}
