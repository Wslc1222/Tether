mod legacy;
mod local;
pub(crate) mod pairing;
use local::Local;
use pairing::DeviceWrite;
mod subscription;
mod surface;
use subscription::Subscription;

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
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
    bonjour,
    feed::Feed,
    lan,
    relay::{self, ConnKey},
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
    lan_enabled: Option<bool>,
}

#[derive(Deserialize)]
struct Init {
    data_dir: PathBuf,
    settings: Settings,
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
    #[serde(rename = "auth.lan_request")]
    LanRequest {
        device_id: String,
        device_name: String,
        nonce: String,
        #[serde(default)]
        initiated_by: pairing::Initiator,
    },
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
    conn_id: ConnKey,
    socket: u64,
    session_gen: u64,
}

enum SnapshotReply {
    Hello {
        target: Target,
        device_id: String,
        since_seq: u64,
        stream_id: Option<String>,
        supports_bots: bool,
        snapshot_sync: bool,
        started: Instant,
        mode: SnapshotMode,
    },
    Rpc {
        target: Target,
        id: Id,
        mode: SnapshotMode,
    },
}

impl SnapshotReply {
    fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Hello {
                started,
                snapshot_sync,
                ..
            } => Some(*started + Duration::from_secs(if *snapshot_sync { 3 } else { 8 })),
            Self::Rpc { .. } => None,
        }
    }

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
    Subscribe(bool),
    Probe(&'static str),
    NavigateSettings,
    Clipboard(&'static str),
    LoadIdentity,
    SaveIdentity(Identity),
    LoadDevices,
    SaveDevices,
    LoadTls,
    SaveTls(lan::Identity),
    RecordRelay,
    Notify,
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
    pub lan_events: mpsc::Receiver<relay::Event>,
    pub invites: JoinSet<bool>,
    local: Local,
    settings: Settings,
    data_dir: PathBuf,
    host_version: String,
    default_name: String,
    os_version: String,
    initialized: bool,
    subscription: Subscription,
    probes: subscription::Probes,
    pair_deadline: Option<Instant>,
    snapshot: Snapshot,
    feed: Feed,
    snapshot_queries: usize,
    snapshot_complete: bool,
    snapshot_failed: bool,
    snapshot_results: Vec<(&'static str, Value)>,
    snapshot_changed: bool,
    degraded_sent: bool,
    snapshot_retry: Option<Instant>,
    snapshot_backoff: Duration,
    snapshot_refreshed: Option<Instant>,
    snapshot_waiters: Vec<SnapshotReply>,
    next_call: u64,
    pending: BTreeMap<u64, (Instant, Call)>,
    identity: Option<Identity>,
    devices: Option<Vec<Device>>,
    writes: VecDeque<DeviceWrite>,
    pair: Option<PairCode>,
    pairing_open: bool,
    pair_expired: bool,
    last_badge: Value,
    confirming: Option<String>,
    paused: bool,
    notice: Option<&'static str>,
    relay_config: Option<relay::Config>,
    relay_task: Option<JoinHandle<()>>,
    outgoing: Option<mpsc::Sender<Value>>,
    socket: u64,
    session_gen: u64,
    authenticated: HashMap<ConnKey, String>,
    surfaces: HashMap<ConnKey, surface::Surface>,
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
            lan_events: mpsc::channel(1).1,
            invites: JoinSet::new(),
            local: Local::default(),
            settings: Settings::default(),
            data_dir: PathBuf::new(),
            host_version: env!("CARGO_PKG_VERSION").into(),
            default_name: rustix::system::uname()
                .nodename()
                .to_string_lossy()
                .into_owned(),
            os_version,
            initialized: false,
            subscription: Subscription::Live, // 清单初始订阅
            pair_deadline: None,
            probes: subscription::Probes::default(),
            snapshot: Snapshot::default(),
            feed: Feed::default(),
            snapshot_queries: 0,
            snapshot_complete: false,
            snapshot_failed: false,
            snapshot_results: Vec::new(),
            snapshot_changed: false,
            degraded_sent: false,
            snapshot_retry: None,
            snapshot_backoff: Duration::from_secs(1),
            snapshot_refreshed: None,
            snapshot_waiters: Vec::new(),
            next_call: 0,
            pending: BTreeMap::new(),
            identity: None,
            devices: None,
            writes: VecDeque::new(),
            pair: None,
            pairing_open: false,
            pair_expired: false,
            last_badge: Value::Null,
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
            Frame::Event { event, params } => {
                if self.host_event(event, params) {
                    return true;
                }
            }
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
        self.reconcile_subscription();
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
                    self.load_secret(IDENTITY_KEY, Call::LoadIdentity);
                    self.load_secret(DEVICES_KEY, Call::LoadDevices);
                    self.update_lan();
                    self.render();
                }
            }
            "settings.updated" => {
                if let Ok(update) = serde_json::from_value::<SettingsUpdate>(params) {
                    if self.settings.auto_connect != update.settings.auto_connect {
                        self.paused = !update.settings.auto_connect.unwrap_or(true);
                    }
                    self.settings = update.settings;
                    self.update_transports();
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
                    if SLOTS.contains(&state.slot.as_str()) {
                        if state.visible {
                            self.local.visible.insert(state.slot.clone());
                        } else {
                            self.local.visible.remove(&state.slot);
                        }
                        self.update_browser();
                    }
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
            _ if !matches!(
                self.subscription,
                Subscription::Live | Subscription::Restoring
            ) => {}
            "plugins.view_updated"
            | "plugins.view_patched"
            | "plugins.surface_event"
            | "plugins.webview_event" => self.live_plugin_event(event, params),
            _ if event.starts_with("core.")
                || event.starts_with("bots.")
                || event == "plugins.changed" =>
            {
                if self.subscription == Subscription::Restoring {
                    self.feed.push(event, params);
                    return false;
                }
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
        if self.authenticated.is_empty() {
            return;
        }
        let convert = event.event.starts_with("bots.") || event.data.get("session").is_some();
        let payload = json!(event);
        self.broadcast(payload, convert, |_| true);
    }

    fn broadcast(
        &mut self,
        payload: Value,
        convert: bool,
        visible: impl Fn(&surface::Surface) -> bool,
    ) {
        let mut groups = [Vec::new(), Vec::new()];
        for key in self.authenticated.keys() {
            let surface = &self.surfaces[key];
            if visible(surface) {
                groups[usize::from(convert && !surface.supports_bots)].push(key.clone());
            }
        }
        for (legacy, keys) in groups.into_iter().enumerate() {
            if keys.is_empty() {
                continue;
            }
            let mut message = payload.clone();
            if legacy == 1 {
                legacy::event(&mut message);
            }
            let mut relay_ids = Vec::new();
            for key in keys {
                match key {
                    ConnKey::Relay(id) => relay_ids.push(id),
                    ConnKey::Lan(_) => {
                        self.forward(&self.target(key), message.clone());
                    }
                }
            }
            if !relay_ids.is_empty() {
                self.send(json!({"type":"relay.broadcast","conn_ids":relay_ids,"payload":message}));
            }
        }
    }

    fn call_finished(&mut self, call: Call, reply: Result<Value, Error>) {
        match call {
            Call::Probe(method) => self.probe_finished(method, reply),
            Call::Subscribe(live) => self.subscribed(live, reply),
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
                    self.update_transports();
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
                    self.update_transports();
                    self.render();
                } else {
                    self.show_notice("无法将主机身份保存到钥匙串。");
                }
            }
            Call::LoadDevices => match read_secret::<Vec<Device>>(reply) {
                Ok(devices) => {
                    self.devices = Some(devices.unwrap_or_default());
                    self.update_transports();
                    self.render();
                }
                Err(()) => self.show_notice("无法从钥匙串读取已配对手机。"),
            },
            Call::SaveDevices => self.device_written(reply.is_ok()),
            Call::LoadTls => self.tls_loaded(read_secret(reply)),
            Call::SaveTls(identity) => self.tls_saved(reply.is_ok().then_some(identity)),
            Call::Notify => {}
            Call::RecordRelay => {
                if reply.is_err() {
                    self.show_notice("无法保存中继配置历史。");
                }
            }
            Call::Snapshot { method, after } => {
                if let Some(value) = reply.ok().filter(|v| subscription::query_result(method, v)) {
                    if self.subscription == Subscription::Restoring
                        || self.snapshot_refreshed.is_some()
                    {
                        // 热刷新期间仍可立即认证。保留上一份完整基线，避免下发半轮结果。
                        self.snapshot_results.push((method, value));
                    } else if self.feed.covers(after) {
                        self.merge_query(method, value, after);
                    }
                } else {
                    self.snapshot_failed = true;
                }
                self.snapshot_queries -= 1;
                if self.snapshot_queries == 0 {
                    // 查询起点被环形缓冲淘汰时不能保证重放完整，整轮重试。
                    self.snapshot_failed |= !self.feed.covers(after);
                    self.finish_snapshot(after);
                }
            }
            Call::Mobile { target, id, method } => {
                if self.is_authenticated(&target) {
                    if method == "core.set_permission_mode" {
                        if let Ok(result) = &reply {
                            self.snapshot.apply_query(&method, result.clone());
                        }
                    }
                    self.mobile_result(&target, id, &method, reply);
                }
            }
        }
    }

    fn refresh_snapshot(&mut self, reply: Option<SnapshotReply>) {
        if let Some(reply) = reply {
            self.snapshot_waiters.push(reply);
        }
        if !matches!(
            self.subscription,
            Subscription::Live | Subscription::Restoring
        ) || self.snapshot_queries > 0
            || self.snapshot_retry.is_some()
        {
            return;
        }
        self.snapshot_failed = false;
        self.snapshot_queries = QUERIES.len();
        let after = self.feed.latest();
        if self.subscription == Subscription::Restoring {
            self.start_baseline(after);
        }
        for &method in QUERIES {
            self.call(method, json!({}), Call::Snapshot { method, after });
        }
    }

    fn merge_query(&mut self, method: &str, value: Value, after: u64) {
        let before = (!self.snapshot_changed && self.surfaces.values().any(|s| s.snapshot_sync))
            .then(|| self.snapshot.query_state(method));
        self.snapshot.apply_query(method, value);
        for event in self.feed.after(after) {
            self.snapshot
                .replay_query_event(method, &event.event, &event.data);
        }
        if before.is_some_and(|old| old != self.snapshot.query_state(method)) {
            self.snapshot_changed = true;
        }
    }

    fn finish_snapshot(&mut self, after: u64) {
        let now = Instant::now();
        self.snapshot_complete = !self.snapshot_failed;
        if self.snapshot_failed {
            self.snapshot_results.clear();
            self.snapshot_retry = Some(now + self.snapshot_backoff);
            self.snapshot_backoff = (self.snapshot_backoff * 2).min(Duration::from_secs(30));
            eprintln!("snapshot_retry");
            // Hello 保留原截止时间。主动刷新失败时不能把部分结果当成完整快照交付。
            let failed: Vec<_> = self
                .snapshot_waiters
                .extract_if(.., |r| matches!(r, SnapshotReply::Rpc { .. }))
                .collect();
            for reply in failed {
                if let SnapshotReply::Rpc { target, id, .. } = reply {
                    if self.is_authenticated(&target) {
                        self.rpc_result(
                            &target,
                            id,
                            Err(Error::new("unavailable", "宿主快照尚未就绪")),
                        );
                    }
                }
            }
            return;
        }

        if self.subscription == Subscription::Restoring {
            self.restore_baseline(after);
        }
        for (method, value) in std::mem::take(&mut self.snapshot_results) {
            self.merge_query(method, value, after);
        }
        self.snapshot_refreshed = Some(now);
        self.snapshot_backoff = Duration::from_secs(1);
        if self.degraded_sent {
            self.feed.rotate_stream();
            self.degraded_sent = false;
            eprintln!("snapshot_converged");
        }
        // 先通知已有连接，再处理本轮直接拿到完整快照的 Hello。
        let changed = std::mem::take(&mut self.snapshot_changed);
        let targets: Vec<_> = self
            .surfaces
            .iter_mut()
            .filter_map(|(conn, surface)| {
                let needs_sync = std::mem::take(&mut surface.needs_snapshot_sync);
                (surface.snapshot_sync && (needs_sync || changed)).then(|| conn.clone())
            })
            .collect();
        for conn in targets {
            let target = self.target(conn);
            if self.is_authenticated(&target) {
                self.forward(
                    &target,
                    json!({"type":"event","seq":0,"event":"mobile.snapshot_invalidated","data":{}}),
                );
            }
        }
        for reply in std::mem::take(&mut self.snapshot_waiters) {
            self.answer_snapshot(reply);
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
                snapshot_sync,
                started,
                mode,
            } => {
                if !self.connected(&target)
                    || self.target(target.conn_id.clone()).session_gen != target.session_gen
                {
                    return;
                }
                if !self
                    .devices
                    .as_ref()
                    .is_some_and(|devices| devices.iter().any(|device| device.id == device_id))
                {
                    self.auth_error(&target, "invalid_device_token", "手机令牌无效或已被吊销");
                    return;
                }
                let mut response = json!({
                    "type": "auth.ok",
                    "host_info": self.host_info(&target.conn_id),
                    "latest_seq": self.feed.latest(),
                    "stream_id": self.feed.stream_id(),
                    "snapshot": self.snapshot.value(mode),
                    "missed_events": self.feed.missed(since_seq, stream_id.as_deref())
                });
                self.attach_relay(&target, &mut response);
                if !supports_bots {
                    legacy::result("mobile.get_snapshot", &mut response["snapshot"]);
                    for frame in response["missed_events"].as_array_mut().unwrap() {
                        legacy::event(frame);
                    }
                }
                if self.forward(&target, response) {
                    let degraded = !self.snapshot_complete;
                    self.degraded_sent |= degraded;
                    let kind = if matches!(target.conn_id, ConnKey::Lan(_)) {
                        "lan"
                    } else {
                        "relay"
                    };
                    let reason = if degraded {
                        "auth_cold_fallback"
                    } else if self.snapshot_refreshed.is_some_and(|last| last >= started) {
                        "auth_cold_ready"
                    } else {
                        "auth_fast"
                    };
                    let surface =
                        self.authenticate_surface(target.conn_id, device_id, supports_bots);
                    surface.snapshot_sync = snapshot_sync;
                    surface.needs_snapshot_sync = degraded && snapshot_sync;
                    eprintln!(
                        "{kind} gen={} {reason} elapsed_ms={}",
                        surface.session_gen,
                        started.elapsed().as_millis()
                    );
                    self.render();
                }
            }
            SnapshotReply::Rpc { target, id, mode } => {
                if self.is_authenticated(&target) {
                    let mut snapshot = self.snapshot.value(mode);
                    snapshot["host_info"] = self.host_info(&target.conn_id);
                    snapshot["latest_seq"] = json!(self.feed.latest());
                    snapshot["stream_id"] = json!(self.feed.stream_id());
                    self.mobile_result(&target, id, "mobile.get_snapshot", Ok(snapshot));
                }
            }
        }
    }

    fn update_transports(&mut self) {
        self.update_lan();
        if let Some(identity) = &mut self.identity {
            if !identity.had_secure_relay
                && relay::parse_url(&self.settings.relay_url).is_some_and(|u| u.scheme() == "wss")
            {
                identity.had_secure_relay = true;
                let record = identity.clone();
                self.save_secret(IDENTITY_KEY, &record, Call::RecordRelay);
            }
        }
        self.update_relay();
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
        self.pair_expired = false;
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
        self.probes
            .targets
            .retain(|(t, _)| matches!(t.conn_id, ConnKey::Lan(_)));
        self.pairing_open = false;
        for conn in self
            .surfaces
            .keys()
            .filter(|k| matches!(k, ConnKey::Relay(_)))
            .cloned()
            .collect::<Vec<_>>()
        {
            self.disconnect(&conn);
        }
        self.snapshot_waiters
            .retain(|r| matches!(r.target().conn_id, ConnKey::Lan(_)));
    }

    pub(crate) fn relay_event(&mut self, event: relay::Event) {
        match event {
            relay::Event::LanReady { id, outgoing } => {
                self.local.outgoing.insert(id, outgoing);
            }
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
                self.connection_closed(&conn_id);
            }
            relay::Event::Forward { conn_id, payload } => {
                let target = self.target(conn_id);
                if self.connected(&target) {
                    self.mobile_frame(target, payload);
                }
            }
        }
        self.reconcile_subscription();
    }

    fn mobile_frame(&mut self, target: Target, payload: Value) {
        if payload["type"] == "auth.lan_request" && matches!(target.conn_id, ConnKey::Relay(_)) {
            self.auth_error(&target, "forbidden", "请在局域网内发起配对");
            return;
        }
        match serde_json::from_value::<MobileFrame>(payload) {
            Ok(MobileFrame::LanRequest {
                device_id,
                device_name,
                nonce,
                initiated_by,
            }) => {
                self.request_lan(target, device_id, device_name, nonce, initiated_by);
            }
            Ok(MobileFrame::Pair {
                pair_code,
                device_id,
                device_name,
            }) => {
                if matches!(target.conn_id, ConnKey::Lan(_)) {
                    self.auth_error(&target, "forbidden", "局域网配对需要核对确认码");
                } else if !auth::valid_device(&device_id, &device_name) {
                    self.auth_error(&target, "invalid_params", "手机 ID 或名称无效");
                } else if PairCode::consume(&mut self.pair, &pair_code, Instant::now()) {
                    self.pair_device(target, device_id, device_name);
                } else {
                    self.auth_error(&target, "invalid_pair_code", "配对码无效或已过期");
                }
            }
            Ok(MobileFrame::Hello {
                device_id,
                device_token,
                since_seq,
                stream_id,
                snapshot_mode,
                capabilities,
            }) => {
                self.cancel_requests(
                    |r| r.target.conn_id == target.conn_id,
                    "lan_request_superseded",
                );
                self.snapshot_waiters
                    .retain(|reply| reply.target().conn_id != target.conn_id);
                self.probes
                    .targets
                    .retain(|(t, _)| t.conn_id != target.conn_id);
                if self.disconnect(&target.conn_id) {
                    self.render();
                }
                if self.valid_device_token(&device_id, &device_token) {
                    let capabilities = capabilities.unwrap_or_default();
                    let since_seq =
                        if self.subscription == Subscription::Live && stream_id.is_some() {
                            since_seq
                        } else {
                            0
                        };
                    let reply = SnapshotReply::Hello {
                        target: self.target(target.conn_id),
                        device_id,
                        since_seq,
                        stream_id,
                        supports_bots: capabilities.iter().any(|item| item == "bots"),
                        snapshot_sync: capabilities.iter().any(|item| item == "snapshot_sync"),
                        started: Instant::now(),
                        mode: snapshot_mode.unwrap_or_default(),
                    };
                    if self.snapshot_complete {
                        self.answer_snapshot(reply);
                        if self
                            .snapshot_refreshed
                            .is_none_or(|last| last.elapsed() >= Duration::from_secs(30))
                        {
                            self.refresh_snapshot(None);
                        }
                    } else {
                        self.refresh_snapshot(Some(reply));
                    }
                } else {
                    self.auth_error(&target, "invalid_device_token", "手机令牌无效或已被吊销");
                }
            }
            Ok(MobileFrame::Probe {
                device_id,
                device_token,
            }) => {
                if self.valid_device_token(&device_id, &device_token) {
                    self.probe(target, device_id);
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
        self.devices.as_ref().is_some_and(|devices| {
            devices
                .iter()
                .any(|device| device.authenticates(device_id, device_token))
        })
    }

    fn revoke_live_connections(&mut self, device_id: &str) {
        self.probes.targets.retain(|(_, id)| id != device_id);
        let waiting=self.snapshot_waiters.extract_if(..,
            |reply| matches!(reply, SnapshotReply::Hello { device_id: id, .. } if id == device_id),
        ).collect::<Vec<_>>();
        for reply in waiting {
            self.auth_error(reply.target(), "invalid_device_token", "手机令牌已被吊销");
        }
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
                    Ok(_) if self.snapshot_retry.is_some() => self.rpc_result(
                        &target,
                        id,
                        Err(Error::new("unavailable", "宿主快照尚未就绪")),
                    ),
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
            _ if method.starts_with("plugins.") && params["plugin_id"] == "mobile-bridge" => self
                .rpc_result(
                    &target,
                    id,
                    Err(Error::new("forbidden", "手机远控配对与管理仅限 Mac 操作")),
                ),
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
            self.reconcile_subscription();
        }
    }

    fn is_authenticated(&self, target: &Target) -> bool {
        self.connected(target)
            && self
                .surfaces
                .get(&target.conn_id)
                .is_some_and(|s| s.session_gen == target.session_gen)
            && self.authenticated.contains_key(&target.conn_id)
    }

    fn send(&mut self, frame: Value) -> bool {
        let Some(outgoing) = &self.outgoing else {
            return false;
        };
        if let Err(err) = outgoing.try_send(frame) {
            let reason = match err {
                mpsc::error::TrySendError::Full(_) => "queue_full",
                mpsc::error::TrySendError::Closed(_) => "peer_closed",
            };
            eprintln!(
                "relay id={} {reason} depth={}",
                self.socket,
                outgoing.max_capacity() - outgoing.capacity()
            );
            self.clear_socket();
            self.render();
            return false;
        }
        true
    }

    fn connected(&self, target: &Target) -> bool {
        match &target.conn_id {
            ConnKey::Relay(_) => {
                self.socket == target.socket
                    && self.outgoing.as_ref().is_some_and(|tx| !tx.is_closed())
            }
            ConnKey::Lan(id) => self
                .local
                .outgoing
                .get(id)
                .is_some_and(|tx| !tx.is_closed()),
        }
    }

    fn forward(&mut self, target: &Target, payload: Value) -> bool {
        match &target.conn_id {
            ConnKey::Relay(id) => {
                target.socket == self.socket
                    && self.send(json!({
                        "type":"relay.forward","conn_id":id,"payload":payload
                    }))
            }
            ConnKey::Lan(id) => {
                let Some(tx) = self.local.outgoing.get(id) else {
                    return false;
                };
                if let Err(reason) = tx.try_send(json!({"type":"relay.forward","payload":payload}))
                {
                    eprintln!("lan id={id} {reason} depth={}", tx.depth());
                    self.connection_closed(&target.conn_id);
                    return false;
                }
                true
            }
        }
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
            ui::OPEN_ACTION | ui::REGENERATE_IN_POPOVER_ACTION | ui::GENERATE_ACTION
                if self.outgoing.is_some() =>
            {
                if action != ui::GENERATE_ACTION {
                    self.pairing_open = true;
                }
                let now = Instant::now();
                if action != ui::OPEN_ACTION
                    || self
                        .pair
                        .as_ref()
                        .is_none_or(|pair| pair.live(now).is_none())
                {
                    let Ok(pair) = PairCode::generate(now) else {
                        self.show_notice("无法生成一次性配对码。");
                        return;
                    };
                    self.pair_deadline = Some(now + Duration::from_secs(pair.remaining(now)));
                    self.pair = Some(pair);
                    self.pair_expired = false;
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
            _ => {
                if let Some(id) = action.strip_prefix("lan_invite:") {
                    self.invite(id);
                } else if let Some(id) = action.strip_prefix("lan_allow:") {
                    self.decide(id, true);
                } else if let Some(id) = action.strip_prefix("lan_deny:") {
                    self.decide(id, false);
                } else if let Some(id) = action.strip_prefix(ui::REVOKE_PREFIX) {
                    if !self.writing(id)
                        && self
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

    fn host_info(&self, conn: &ConnKey) -> Value {
        json!({
            "host_id": self.identity.as_ref().map(|identity| &identity.host_id),
            "host_name": self.host_name(),
            "os_version": self.os_version,
            "tether_version": self.host_version,
            "transport": match conn {ConnKey::Lan(_)=>"局域网直连",ConnKey::Relay(_)=>"自建中继"}
        })
    }

    fn render_slots(&mut self, slots: &[&str]) {
        let mut online = HashMap::new();
        for (conn, id) in &self.authenticated {
            let (lan, relay) = online.entry(id).or_insert((false, false));
            match conn {
                ConnKey::Lan(_) => *lan = true,
                ConnKey::Relay(_) => *relay = true,
            }
        }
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
            lan_status: if !self.settings.lan_enabled.unwrap_or(true) {
                "局域网已关闭"
            } else if self.local.error.is_some() {
                "局域网不可用"
            } else if self.local.port.is_some() {
                "局域网直连可用"
            } else {
                "局域网初始化中"
            },
            lan_ready: self.local.port.is_some(),
            lan_notice: self.local.error.or(self
                .local
                .dns_failed
                .then_some("Bonjour 发现不可用，请检查本地网络权限。")),
            approvals: &self.local.requests,
            now: Instant::now(),
            phones: &self.local.phones,
            status,
            host_id: self
                .identity
                .as_ref()
                .map(|identity| identity.host_id.as_str()),
            online_count: online.len(),
            can_pair: self.outgoing.is_some(),
            pairing_open: self.pairing_open,
            pair_expired: self.pair_expired,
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
                .map(|device| {
                    let (lan, relay) = online.get(&device.id).copied().unwrap_or_default();
                    ui::Device {
                        id: &device.id,
                        name: &device.name,
                        online: lan || relay,
                        lan,
                        relay,
                        updating: self.writing(&device.id),
                    }
                })
                .collect(),
            notice: self.notice,
        };
        let badge = panel.header_badge();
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
        // 每次 set_badge 都会触发可重放的 plugins.changed 广播。
        if self.last_badge != badge {
            self.last_badge = badge.clone();
            self.outbox.push(Frame::event("ui.set_badge", badge));
        }
        self.outbox.extend(frames);
    }

    fn show_notice(&mut self, notice: &'static str) {
        self.notice = Some(notice);
        self.render();
    }

    fn render(&mut self) {
        self.render_slots(&SLOTS);
    }

    pub(crate) fn next_tick(&self) -> Option<Instant> {
        let now = Instant::now();
        let countdown = |expires: Instant| {
            let remaining = expires.saturating_duration_since(now);
            let seconds = remaining.as_nanos().div_ceil(1_000_000_000) as u64;
            expires - Duration::from_secs(seconds.saturating_sub(1))
        };
        let subscription_retry = match self.subscription {
            Subscription::Retry(at) => Some(at),
            _ => None,
        };
        self.snapshot_waiters
            .iter()
            .filter_map(SnapshotReply::deadline)
            .chain(self.pending.first_key_value().map(|(_, (at, _))| *at))
            .chain(self.snapshot_retry)
            .chain(subscription_retry)
            .chain(self.local.browse_poll)
            .chain(
                self.local
                    .requests
                    .iter()
                    .map(|request| countdown(request.expires)),
            )
            .chain(self.pair.as_ref().and(self.pair_deadline).map(countdown))
            .min()
    }

    pub(crate) fn tick(&mut self) {
        let now = Instant::now();
        if self.snapshot_retry.is_some_and(|retry| retry <= now) {
            self.snapshot_retry = None;
            self.refresh_snapshot(None);
        }
        let expired: Vec<_> = self
            .snapshot_waiters
            .extract_if(.., |r| r.deadline().is_some_and(|deadline| deadline <= now))
            .collect();
        for reply in expired {
            if self.subscription == Subscription::Live {
                self.answer_snapshot(reply);
            } else {
                self.auth_error(
                    reply.target(),
                    "unavailable",
                    "宿主订阅或快照尚未就绪，请重新连接",
                );
            }
        }
        self.expire_requests(now);
        if self.local.browse_poll.is_some_and(|at| at <= now) {
            self.local.browse_poll = Some(now + Duration::from_secs(1));
            self.poll_bonjour();
        }
        for request in &self.local.requests {
            let node = ui::sas_countdown(request, now);
            for slot in SLOTS {
                if slot == "popover" && self.pairing_open {
                    continue;
                }
                self.outbox.push(Frame::event(
                    "ui.render_patch",
                    json!({"slot":slot,"key":node["key"],"node":node}),
                ));
            }
        }
        if let Some(pair) = &self.pair {
            let seconds = pair.remaining(now);
            if seconds == 0 {
                self.pair = None;
                self.pair_expired = true;
                self.render();
            } else if self.outgoing.is_some() {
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
        self.reconcile_subscription();
    }
}

fn read_secret<T: DeserializeOwned>(reply: Result<Value, Error>) -> Result<Option<T>, ()> {
    let result = reply.map_err(|_| ())?;
    match result.get("value") {
        Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => serde_json::from_str(value).map(Some).map_err(|_| ()),
        _ => Err(()),
    }
}

#[cfg(test)]
mod tests;
