use crate::{
    set_status, BotAdapter, BotConnectionState, BotError, BotStatus, DotBotAdapter,
    GeminiBotAdapter, GrokBotAdapter, MacOsKeychainStore, SecretStore,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    env, fs,
    future::Future,
    io,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, RwLock,
    },
};
use tether_core::{SessionEvent, TetherRuntime};
use tokio::{
    runtime::Handle,
    sync::{broadcast, watch},
    task::JoinSet,
};
use tokio_util::sync::CancellationToken;
use url::Url;

const STATUS_BROADCAST_CAPACITY: usize = 128;

pub type BotConnectCallback = Arc<
    dyn Fn(BotConfig) -> Pin<Box<dyn Future<Output = Result<(), BotError>> + Send>> + Send + Sync,
>;
pub type BotDisconnectCallback =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<(), BotError>> + Send>> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BotConfigFieldKind {
    Text,
    Port,
    WebUrl,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BotConfigValue {
    Text(String),
    Port(u16),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BotConfigField {
    pub id: Cow<'static, str>,
    pub label: Cow<'static, str>,
    pub kind: BotConfigFieldKind,
    /// 密钥使用 Text 类型渲染密码框，读取时仅返回是否已配置。
    pub secret: bool,
    pub required: bool,
    pub default: Option<BotConfigValue>,
}

impl BotConfigField {
    fn accepts(&self, value: &BotConfigValue) -> bool {
        match (self.kind, value) {
            (BotConfigFieldKind::Text, BotConfigValue::Text(_))
            | (BotConfigFieldKind::Port, BotConfigValue::Port(_)) => true,
            (BotConfigFieldKind::WebUrl, BotConfigValue::Text(value)) => Url::parse(value.trim())
                .is_ok_and(|url| {
                    matches!(url.scheme(), "http" | "https")
                        && url.has_host()
                        && url.username().is_empty()
                        && url.password().is_none()
                }),
            _ => false,
        }
    }
}

pub(crate) const WEB_URL_FIELD: BotConfigField = BotConfigField {
    id: Cow::Borrowed("web_url"),
    label: Cow::Borrowed("Bot 网页入口 URL（选填）"),
    kind: BotConfigFieldKind::WebUrl,
    secret: false,
    required: false,
    default: None,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotWebPresentation {
    /// 与入口同源的路由命名空间，以斜杠结尾。
    pub route_prefix: Option<Cow<'static, str>>,
    pub excluded_routes: Cow<'static, [Cow<'static, str>]>,
    pub target: Cow<'static, str>,
    pub content: Cow<'static, str>,
    pub required: Cow<'static, [Cow<'static, str>]>,
    pub flush_overlay: Option<Cow<'static, str>>,
    pub collapse_variable: Option<Cow<'static, str>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BotDescriptor {
    pub id: Cow<'static, str>,
    pub display_name: Cow<'static, str>,
    pub web_url: Option<Cow<'static, str>>,
    pub web_presentation: Option<BotWebPresentation>,
    pub web_notification: Option<BotWebNotification>,
    pub fields: Cow<'static, [BotConfigField]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotWebNotification {
    /// 标记网页正在生成回复的 DOM 选择器，留空时使用宿主通用规则。
    pub busy_selectors: Cow<'static, [Cow<'static, str>]>,
    /// 提取最新回复摘要的 DOM 选择器，留空时使用宿主通用规则。
    pub latest_message_selectors: Cow<'static, [Cow<'static, str>]>,
    /// 明确标记对方消息的 DOM 选择器。
    pub incoming_message_selectors: Cow<'static, [Cow<'static, str>]>,
    /// 明确标记用户自发消息的 DOM 选择器。
    pub outgoing_message_selectors: Cow<'static, [Cow<'static, str>]>,
    /// 按优先顺序查找主消息区的 DOM 选择器。
    pub message_container_selectors: Cow<'static, [Cow<'static, str>]>,
}

/// 通用动态 Bot 适配器：支持仅网页入口或通过异步回调接入的插件 Bot。
pub struct DynamicBotAdapter {
    descriptor: BotDescriptor,
    status: watch::Sender<BotStatus>,
    on_connect: Option<BotConnectCallback>,
    on_disconnect: Option<BotDisconnectCallback>,
}

pub type WebOnlyBotAdapter = DynamicBotAdapter;

impl DynamicBotAdapter {
    pub fn web_only(descriptor: BotDescriptor) -> Self {
        Self::new(descriptor, None, None)
    }

    pub fn new(
        descriptor: BotDescriptor,
        on_connect: Option<BotConnectCallback>,
        on_disconnect: Option<BotDisconnectCallback>,
    ) -> Self {
        let status = watch::channel(BotStatus {
            bot_id: descriptor.id.as_ref().to_owned(),
            display_name: descriptor.display_name.as_ref().to_owned(),
            state: BotConnectionState::Disconnected,
            detail: None,
        })
        .0;
        Self {
            descriptor,
            status,
            on_connect,
            on_disconnect,
        }
    }

    pub fn set_status(&self, state: BotConnectionState, detail: Option<String>) {
        set_status(&self.status, state, detail);
    }
}

#[async_trait]
impl BotAdapter for DynamicBotAdapter {
    fn descriptor(&self) -> &BotDescriptor {
        &self.descriptor
    }

    fn subscribe_status(&self) -> watch::Receiver<BotStatus> {
        self.status.subscribe()
    }

    async fn connect(self: Arc<Self>, config: BotConfig) -> Result<(), BotError> {
        let Some(callback) = self.on_connect.clone() else {
            set_status(&self.status, BotConnectionState::LocalReady, None);
            return Ok(());
        };
        match (callback)(config).await {
            Ok(()) => {
                set_status(&self.status, BotConnectionState::Connected, None);
                Ok(())
            }
            Err(error) => {
                set_status(
                    &self.status,
                    BotConnectionState::Error,
                    Some(error.to_string()),
                );
                Err(error)
            }
        }
    }

    async fn disconnect(&self) -> Result<(), BotError> {
        let result = if let Some(callback) = self.on_disconnect.clone() {
            (callback)().await
        } else {
            Ok(())
        };
        set_status(&self.status, BotConnectionState::Disconnected, None);
        result
    }

    fn push_event(&self, _event: &SessionEvent) -> Result<(), BotError> {
        Ok(())
    }
}

type ConfigValues = BTreeMap<String, BotConfigValue>;
type PersistedSettings = BTreeMap<String, PersistedBotSettings>;

#[derive(Clone, Default, Deserialize, Serialize)]
struct PersistedBotSettings {
    #[serde(default)]
    auto_connect: bool,
    #[serde(flatten)]
    values: ConfigValues,
}

#[derive(Debug, Serialize)]
pub struct BotConfigSnapshot {
    pub values: BTreeMap<String, BotConfigValue>,
    pub configured_secrets: BTreeSet<String>,
}

/// 交给适配器的配置快照。凭据只能按字段读取。
pub struct BotConfig {
    pub(crate) subscriptions: Arc<crate::mcp_events::SubscriptionStore>,
    pub(crate) binding: CancellationToken,
    values: ConfigValues,
    secrets: BTreeMap<String, String>,
}

impl BotConfig {
    pub fn text(&self, field: &str) -> Option<&str> {
        match self.values.get(field)? {
            BotConfigValue::Text(value) => Some(value),
            _ => None,
        }
    }

    pub fn port(&self, field: &str) -> Option<u16> {
        match self.values.get(field)? {
            BotConfigValue::Port(value) => Some(*value),
            _ => None,
        }
    }

    pub fn secret(&self, field: &str) -> Option<&str> {
        self.secrets.get(field).map(String::as_str)
    }
}

pub struct BotManager {
    pub(crate) subscriptions: Arc<crate::mcp_events::SubscriptionStore>,
    config_path: PathBuf,
    settings: Mutex<PersistedSettings>,
    secrets: Arc<dyn SecretStore>,
    adapters: Arc<RwLock<BTreeMap<String, Arc<ManagedBot>>>>,
    adapters_changed: watch::Sender<()>,
    status_tx: broadcast::Sender<BotStatus>,
    watched: Arc<Mutex<BTreeSet<String>>>,
    forwarder_started: AtomicBool,
    stop: CancellationToken,
}

struct ManagedBot {
    adapter: Arc<dyn BotAdapter>,
    transition: tokio::sync::Mutex<()>,
}

impl Drop for BotManager {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl BotManager {
    pub fn open_default(runtime: Arc<TetherRuntime>) -> Result<Self, BotError> {
        let secrets: Arc<dyn SecretStore> = if env::var("TETHER_SECRET_STORE")
            .is_ok_and(|value| value.trim().eq_ignore_ascii_case("memory"))
        {
            Arc::new(crate::MemorySecretStore::default())
        } else {
            Arc::new(MacOsKeychainStore)
        };
        let adapters: [Arc<dyn BotAdapter>; 3] = [
            Arc::new(DotBotAdapter::new(runtime.clone())),
            Arc::new(GrokBotAdapter::new(runtime.clone())),
            Arc::new(GeminiBotAdapter::new(runtime, secrets.clone())),
        ];
        let (path, legacy) = Self::default_config_paths()?;
        Self::open_with_fallback(path, legacy, secrets, adapters)
    }

    pub fn default_config_path() -> Result<PathBuf, BotError> {
        Self::default_config_paths().map(|(path, _)| path)
    }

    fn default_config_paths() -> Result<(PathBuf, Option<PathBuf>), BotError> {
        for key in ["TETHER_BOTS_CONFIG_PATH", "TETHER_BRAINS_CONFIG_PATH"] {
            if let Some(path) = env::var_os(key).filter(|path| !path.is_empty()) {
                return Ok((path.into(), None));
            }
        }
        let dir = env::home_dir()
            .ok_or_else(|| BotError::ConfigStorage("无法确定 Tether 配置目录".into()))?
            .join(".local/share/tether");
        Ok((dir.join("bots.json"), Some(dir.join("brains.json"))))
    }

    pub fn open(
        config_path: impl Into<PathBuf>,
        secrets: Arc<dyn SecretStore>,
        adapters: impl IntoIterator<Item = Arc<dyn BotAdapter>>,
    ) -> Result<Self, BotError> {
        Self::open_with_fallback(config_path.into(), None, secrets, adapters)
    }

    fn open_with_fallback(
        config_path: PathBuf,
        legacy: Option<PathBuf>,
        secrets: Arc<dyn SecretStore>,
        adapters: impl IntoIterator<Item = Arc<dyn BotAdapter>>,
    ) -> Result<Self, BotError> {
        let adapters: BTreeMap<String, Arc<ManagedBot>> = adapters
            .into_iter()
            .map(|adapter| {
                (
                    adapter.descriptor().id.as_ref().to_owned(),
                    Arc::new(ManagedBot {
                        adapter,
                        transition: tokio::sync::Mutex::new(()),
                    }),
                )
            })
            .collect();
        let data = match (fs::read(&config_path), legacy) {
            (Err(error), Some(path)) if error.kind() == io::ErrorKind::NotFound => fs::read(path),
            (result, _) => result,
        };
        let mut settings: PersistedSettings = match data {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                BotError::ConfigStorage(format!(
                    "JSON 格式错误（第 {} 行，第 {} 列）",
                    error.line(),
                    error.column()
                ))
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(config_io(error)),
        };
        for (id, saved) in &mut settings {
            if let Some(bot) = adapters.get(id.as_str()) {
                sanitize_settings(saved, bot.adapter.descriptor());
            }
        }
        let (adapters_changed, _) = watch::channel(());
        let (status_tx, _) = broadcast::channel(STATUS_BROADCAST_CAPACITY);
        let subscriptions = crate::mcp_events::SubscriptionStore::new(
            config_path.with_file_name("mcp-event-subscriptions.json"),
            secrets.clone(),
        );
        subscriptions.reconcile();
        Ok(Self {
            subscriptions,
            config_path,
            settings: Mutex::new(settings),
            secrets,
            adapters: Arc::new(RwLock::new(adapters)),
            adapters_changed,
            status_tx,
            watched: Arc::new(Mutex::new(BTreeSet::new())),
            forwarder_started: AtomicBool::new(false),
            stop: CancellationToken::new(),
        })
    }

    /// 在运行期注册新的 Bot 适配器（如插件提供的 Bot），并保留已持久化配置中的有效字段。
    pub fn register_adapter(&self, adapter: Arc<dyn BotAdapter>) -> Result<(), BotError> {
        let descriptor = adapter.descriptor().clone();
        let id = descriptor.id.as_ref().trim().to_owned();
        if id.is_empty() || id != descriptor.id.as_ref() {
            return Err(BotError::InvalidConfig(
                "Bot ID 不能为空或含首尾空白".into(),
            ));
        }
        {
            let mut adapters = self.adapters.write().unwrap();
            if adapters.contains_key(&id) {
                return Err(BotError::InvalidConfig(format!("Bot 适配器已存在: {id}")));
            }
            if let Some(saved) = self.settings.lock().unwrap().get_mut(&id) {
                sanitize_settings(saved, &descriptor);
            }
            adapters.insert(
                id.clone(),
                Arc::new(ManagedBot {
                    adapter: adapter.clone(),
                    transition: tokio::sync::Mutex::new(()),
                }),
            );
        }
        if self.forwarder_started.load(Ordering::Acquire) {
            if let Ok(handle) = Handle::try_current() {
                spawn_adapter_watcher(
                    id,
                    adapter,
                    self.status_tx.clone(),
                    self.stop.child_token(),
                    &handle,
                    &self.watched,
                    true,
                );
            }
        }
        self.adapters_changed.send_replace(());
        Ok(())
    }

    pub fn descriptors(&self) -> Vec<BotDescriptor> {
        self.adapters
            .read()
            .unwrap()
            .values()
            .map(|bot| bot.adapter.descriptor().clone())
            .collect()
    }

    pub fn descriptor(&self, id: &str) -> Option<BotDescriptor> {
        self.adapters
            .read()
            .unwrap()
            .get(id)
            .map(|bot| bot.adapter.descriptor().clone())
    }

    /// 解析网页入口，无需访问钥匙串或连接适配器。
    pub fn web_url(&self, id: &str) -> Option<String> {
        let default = {
            let adapters = self.adapters.read().unwrap();
            adapters
                .get(id)?
                .adapter
                .descriptor()
                .web_url
                .as_deref()?
                .to_owned()
        };
        let settings = self.settings.lock().unwrap();
        match settings
            .get(id)
            .and_then(|settings| settings.values.get(WEB_URL_FIELD.id.as_ref()))
        {
            Some(BotConfigValue::Text(url)) => Some(url.trim().to_owned()),
            _ => Some(default),
        }
    }

    pub fn statuses(&self) -> Vec<BotStatus> {
        self.adapters
            .read()
            .unwrap()
            .values()
            .map(|bot| bot.adapter.status())
            .collect()
    }

    pub fn auto_connect(&self, id: &str) -> bool {
        self.settings
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|settings| settings.auto_connect)
    }

    /// 可立即借用当前状态，也可等待该适配器的下一次状态更新。
    pub fn subscribe_status(&self, id: &str) -> Result<watch::Receiver<BotStatus>, BotError> {
        Ok(self.bot(id)?.adapter.subscribe_status())
    }

    /// 一次性订阅当前全部已注册 Bot 的独立状态通道。
    pub fn subscribe_all(&self) -> Vec<(String, watch::Receiver<BotStatus>)> {
        self.adapters
            .read()
            .unwrap()
            .iter()
            .map(|(id, bot)| (id.clone(), bot.adapter.subscribe_status()))
            .collect()
    }

    /// 当有新 Bot 通过 `register_adapter` 注册时收到通知。
    pub fn subscribe_adapters(&self) -> watch::Receiver<()> {
        self.adapters_changed.subscribe()
    }

    /// 订阅所有 Bot（含后续动态注册的 Bot）聚合后的状态变化广播。
    pub fn status_events(&self) -> broadcast::Receiver<BotStatus> {
        let receiver = self.status_tx.subscribe();
        self.ensure_status_forwarder();
        receiver
    }

    fn ensure_status_forwarder(&self) {
        let Ok(handle) = Handle::try_current() else {
            return;
        };
        if self
            .forwarder_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let current: Vec<(String, Arc<dyn BotAdapter>)> = self
            .adapters
            .read()
            .unwrap()
            .iter()
            .map(|(id, bot)| (id.clone(), bot.adapter.clone()))
            .collect();
        for (id, adapter) in current {
            spawn_adapter_watcher(
                id,
                adapter,
                self.status_tx.clone(),
                self.stop.child_token(),
                &handle,
                &self.watched,
                false,
            );
        }
        let adapters = self.adapters.clone();
        let mut changed = self.adapters_changed.subscribe();
        let status_tx = self.status_tx.clone();
        let watched = self.watched.clone();
        let stop = self.stop.child_token();
        let spawn_handle = handle.clone();
        handle.spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    result = changed.changed() => {
                        if result.is_err() {
                            break;
                        }
                        let snapshot: Vec<(String, Arc<dyn BotAdapter>)> = adapters
                            .read()
                            .unwrap()
                            .iter()
                            .map(|(id, bot)| (id.clone(), bot.adapter.clone()))
                            .collect();
                        for (id, adapter) in snapshot {
                            spawn_adapter_watcher(
                                id,
                                adapter,
                                status_tx.clone(),
                                stop.child_token(),
                                &spawn_handle,
                                &watched,
                                true,
                            );
                        }
                    }
                }
            }
        });
    }

    pub fn config(&self, id: &str) -> Result<BotConfigSnapshot, BotError> {
        let bot = self.bot(id)?;
        let descriptor = bot.adapter.descriptor();
        let mut configured_secrets = BTreeSet::new();
        for field in descriptor.fields.iter().filter(|field| field.secret) {
            if self.secrets.get(&format!("{id}.{}", field.id))?.is_some() {
                configured_secrets.insert(field.id.as_ref().to_owned());
            }
        }
        Ok(BotConfigSnapshot {
            values: self.values(descriptor),
            configured_secrets,
        })
    }

    /// 更新单个设置字段。传入 None 时清除该设置，恢复默认值或删除凭据。
    pub fn set_config_value(
        &self,
        id: &str,
        field_id: &str,
        value: Option<BotConfigValue>,
    ) -> Result<(), BotError> {
        let bot = self.bot(id)?;
        let field = bot
            .adapter
            .descriptor()
            .fields
            .iter()
            .find(|field| field.id == field_id)
            .cloned()
            .ok_or_else(|| BotError::InvalidConfig("未知配置字段".into()))?;
        if field.secret {
            let account = format!("{id}.{field_id}");
            match value {
                Some(BotConfigValue::Text(value)) if !value.trim().is_empty() => {
                    self.secrets.set(&account, &value)
                }
                None => self.secrets.delete(&account),
                _ => Err(BotError::InvalidConfig(format!(
                    "{}需要非空文本",
                    field.label
                ))),
            }?;
            self.subscriptions.invalidate(id);
            return bot.adapter.invalidate_grants();
        }
        if value.as_ref().is_some_and(|value| !field.accepts(value)) {
            let message = if field.kind == BotConfigFieldKind::WebUrl {
                "Bot 网页入口须为不含账号或密码的 HTTP 或 HTTPS 地址".into()
            } else {
                format!("{}类型不正确", field.label)
            };
            return Err(BotError::InvalidConfig(message));
        }
        let mut rebind = false;
        self.update_settings(|settings| {
            rebind = bot.adapter.binds_grants(field_id)
                && settings.get(id).and_then(|s| s.values.get(field_id)) != value.as_ref();
            if let Some(value) = value {
                settings
                    .entry(id.into())
                    .or_default()
                    .values
                    .insert(field_id.into(), value);
                true
            } else {
                settings
                    .get_mut(id)
                    .is_some_and(|settings| settings.values.remove(field_id).is_some())
            }
        })?;
        if rebind {
            self.subscriptions.invalidate(id);
            bot.adapter.invalidate_grants()?;
        }
        Ok(())
    }

    fn update_settings(
        &self,
        update: impl FnOnce(&mut PersistedSettings) -> bool,
    ) -> Result<(), BotError> {
        let mut settings = self.settings.lock().unwrap();
        let mut next = settings.clone();
        if !update(&mut next) {
            return Ok(());
        }
        let parent = self
            .config_path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(config_io)?;
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(config_io)?;
        serde_json::to_writer_pretty(&mut file, &next)
            .map_err(|_| BotError::ConfigStorage("无法写入配置 JSON".into()))?;
        file.persist(&self.config_path)
            .map_err(|error| config_io(error.error))?;
        *settings = next;
        Ok(())
    }

    pub async fn connect(&self, id: &str) -> Result<(), BotError> {
        let bot = self.bot(id)?;
        // 凭据读取期间收到的断开操作也按同一适配器的操作顺序执行。
        let _transition = bot.transition.lock().await;
        let adapter = bot.adapter.clone();
        let descriptor = adapter.descriptor().clone();
        let values = self.values(&descriptor);
        let store = self.secrets.clone();
        let subscriptions = self.subscriptions.clone();
        let binding = subscriptions.binding(id);
        let config = tokio::task::spawn_blocking(move || {
            let mut secrets = BTreeMap::new();
            for field in descriptor.fields.iter() {
                let configured = if field.secret {
                    if let Some(value) = store.get(&format!("{}.{}", descriptor.id, field.id))? {
                        secrets.insert(field.id.as_ref().to_owned(), value);
                        true
                    } else {
                        false
                    }
                } else {
                    values.contains_key(field.id.as_ref())
                };
                if field.required && !configured {
                    return Err(BotError::InvalidConfig(format!("缺少{}", field.label)));
                }
            }
            Ok(BotConfig {
                values,
                secrets,
                subscriptions,
                binding,
            })
        })
        .await
        .map_err(|_| BotError::SecretStorage("凭据读取任务异常退出".into()))??;
        adapter.clone().connect(config).await?;
        if let Err(error) = self.set_auto_connect(id, true) {
            let _ = adapter.disconnect().await;
            return Err(error);
        }
        Ok(())
    }

    pub async fn disconnect(&self, id: &str) -> Result<(), BotError> {
        let bot = self.bot(id)?;
        let _transition = bot.transition.lock().await;
        let saved = self.set_auto_connect(id, false);
        let disconnected = bot.adapter.disconnect().await;
        saved.and(disconnected)
    }

    /// 由应用在启停请求收尾后调用，保留每个 Bot 的自动重连设置。
    pub async fn disconnect_all_for_shutdown(&self) {
        let adapters: Vec<_> = self
            .adapters
            .read()
            .unwrap()
            .values()
            .map(|bot| bot.adapter.clone())
            .collect();
        let mut disconnects = JoinSet::new();
        for adapter in adapters {
            disconnects.spawn(async move {
                let _ = adapter.disconnect().await;
            });
        }
        while disconnects.join_next().await.is_some() {}
    }

    fn set_auto_connect(&self, id: &str, enabled: bool) -> Result<(), BotError> {
        self.update_settings(|settings| {
            if settings
                .get(id)
                .is_some_and(|settings| settings.auto_connect == enabled)
            {
                return false;
            }
            settings.entry(id.into()).or_default().auto_connect = enabled;
            true
        })
    }

    fn bot(&self, id: &str) -> Result<Arc<ManagedBot>, BotError> {
        self.adapters
            .read()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| BotError::InvalidConfig("未知 Bot 适配器".into()))
    }

    fn values(&self, descriptor: &BotDescriptor) -> ConfigValues {
        let settings = self.settings.lock().unwrap();
        let saved = settings.get(descriptor.id.as_ref());
        descriptor
            .fields
            .iter()
            .filter(|field| !field.secret)
            .filter_map(|field| {
                saved
                    .and_then(|settings| settings.values.get(field.id.as_ref()))
                    .or(field.default.as_ref())
                    .map(|value| (field.id.as_ref().to_owned(), value.clone()))
            })
            .collect()
    }
}

fn sanitize_settings(saved: &mut PersistedBotSettings, descriptor: &BotDescriptor) {
    saved.values.retain(|key, value| {
        descriptor
            .fields
            .iter()
            .any(|field| field.id == key.as_str() && !field.secret && field.accepts(value))
    });
}

fn spawn_adapter_watcher(
    id: String,
    adapter: Arc<dyn BotAdapter>,
    status_tx: broadcast::Sender<BotStatus>,
    stop: CancellationToken,
    handle: &Handle,
    watched: &Mutex<BTreeSet<String>>,
    emit_initial: bool,
) {
    if !watched.lock().unwrap().insert(id) {
        return;
    }
    let mut rx = adapter.subscribe_status();
    let initial = rx.borrow_and_update().clone();
    if emit_initial {
        let _ = status_tx.send(initial);
    }
    handle.spawn(async move {
        loop {
            tokio::select! {
                _ = stop.cancelled() => break,
                changed = rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let _ = status_tx.send(rx.borrow_and_update().clone());
                }
            }
        }
    });
}

fn config_io(error: io::Error) -> BotError {
    BotError::ConfigStorage(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemorySecretStore;
    use tether_core::SqliteStore;

    #[test]
    fn bot_web_presentation_serializes_in_camel_case() {
        let json = serde_json::to_value(BotWebPresentation {
            route_prefix: None,
            excluded_routes: Cow::Borrowed(&[]),
            target: "aside".into(),
            content: "main".into(),
            required: Cow::Borrowed(&[]),
            flush_overlay: Some(".overlay".into()),
            collapse_variable: Some("--rail-width".into()),
        })
        .unwrap();
        assert_eq!(json["flushOverlay"], ".overlay");
        assert_eq!(json["collapseVariable"], "--rail-width");
        assert!(json.get("flush_overlay").is_none());
        assert!(json.get("collapse_variable").is_none());
    }

    #[test]
    fn default_config_migrates_only_without_explicit_paths() {
        const CASE: &str = "TETHER_TEST_BOT_CONFIG_CASE";
        let Ok(case) = env::var(CASE) else {
            for case in ["default", "legacy", "both"] {
                let home = tempfile::tempdir().unwrap();
                let mut command = std::process::Command::new(env::current_exe().unwrap());
                command
                    .args([
                        "--exact",
                        "manager::tests::default_config_migrates_only_without_explicit_paths",
                    ])
                    .env(CASE, case)
                    .env("HOME", home.path())
                    .env("TETHER_SECRET_STORE", "memory")
                    .env_remove("TETHER_BOTS_CONFIG_PATH")
                    .env_remove("TETHER_BRAINS_CONFIG_PATH");
                if case != "default" {
                    command.env("TETHER_BRAINS_CONFIG_PATH", home.path().join("old.json"));
                }
                if case == "both" {
                    command.env("TETHER_BOTS_CONFIG_PATH", home.path().join("new.json"));
                }
                let output = command.output().unwrap();
                assert!(
                    output.status.success()
                        && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                    "{case}: {}",
                    String::from_utf8_lossy(&output.stdout)
                );
            }
            return;
        };
        let home = PathBuf::from(env::var_os("HOME").unwrap());
        let dir = home.join(".local/share/tether");
        fs::create_dir_all(&dir).unwrap();
        let path = match case.as_str() {
            "both" => home.join("new.json"),
            "legacy" => home.join("old.json"),
            _ => dir.join("bots.json"),
        };
        assert_eq!(BotManager::default_config_path().unwrap(), path);
        let legacy = path.with_file_name("brains.json");
        let old = r#"{"dot":{"local_port":12345}}"#;
        fs::write(&legacy, old).unwrap();
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let manager = BotManager::open_default(runtime.clone()).unwrap();
        assert_eq!(
            manager.config("dot").unwrap().values["local_port"],
            BotConfigValue::Port(if case == "default" { 12345 } else { 0 })
        );
        assert!(!path.exists());
        manager
            .set_config_value("dot", "local_port", Some(BotConfigValue::Port(23456)))
            .unwrap();
        assert!(path.exists());
        assert_eq!(fs::read_to_string(legacy).unwrap(), old);
        assert_eq!(
            BotManager::open_default(runtime)
                .unwrap()
                .config("dot")
                .unwrap()
                .values["local_port"],
            BotConfigValue::Port(23456)
        );
    }

    #[test]
    fn open_default_exposes_builtin_bots() {
        const ISOLATED: &str = "TETHER_TEST_DEFAULT_BOTS_ISOLATED";
        if env::var_os(ISOLATED).is_none() {
            let directory = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "manager::tests::open_default_exposes_builtin_bots",
                ])
                .env(ISOLATED, "1")
                .env("TETHER_SECRET_STORE", "memory")
                .env(
                    "TETHER_BOTS_CONFIG_PATH",
                    directory.path().join("bots.json"),
                )
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let manager = BotManager::open_default(runtime.clone()).unwrap();
        let account = manager.config_path.to_string_lossy();
        let secret = "preview-test-credential";
        manager.secrets.set(&account, secret).unwrap();
        assert_eq!(
            manager.secrets.get(&account).unwrap().as_deref(),
            Some(secret)
        );
        assert!(!manager.config_path.exists());
        let reopened_secret = BotManager::open_default(runtime)
            .unwrap()
            .secrets
            .get(&account)
            .unwrap();
        manager.secrets.delete(&account).unwrap();
        assert_eq!(manager.secrets.get(&account).unwrap(), None);
        assert_eq!(reopened_secret, None);
        let descriptors = manager.descriptors();
        assert_eq!(
            descriptors
                .iter()
                .map(|bot| (bot.id.as_ref(), bot.display_name.as_ref()))
                .collect::<Vec<_>>(),
            [
                ("dot", "OpenAI Dot"),
                ("gemini", "Gemini Agent"),
                ("grok", "Grok Bot")
            ]
        );
        let fields = &descriptors[2].fields;
        assert_eq!(
            fields
                .iter()
                .map(|field| field.id.as_ref())
                .collect::<Vec<_>>(),
            [
                "public_base_url",
                "local_port",
                "bearer_token",
                "tunnel_command",
                "web_url",
            ]
        );
        assert_eq!(fields[1].default, Some(BotConfigValue::Port(0)));
        assert!(fields[2].secret && fields[2].required);
        assert_eq!(
            manager.web_url("dot").as_deref(),
            Some("https://chatgpt.com/dots/home")
        );
        assert_eq!(manager.web_url("grok").as_deref(), Some("https://grok.com"));
        assert_eq!(descriptors[2].web_presentation, None);
        for (descriptor, busy, latest) in [
            (
                &descriptors[0],
                "button[data-testid='stop-button']",
                "[data-message-author-role='assistant']",
            ),
            (
                &descriptors[2],
                "[aria-busy='true']",
                "[data-testid*='message' i]",
            ),
        ] {
            let json = serde_json::to_value(descriptor).unwrap();
            let rules = descriptor.web_notification.as_ref().unwrap();
            assert!(rules.busy_selectors.contains(&busy.into()));
            assert!(rules.latest_message_selectors.contains(&latest.into()));
            assert_eq!(
                json["web_notification"],
                serde_json::json!({
                    "busySelectors": rules.busy_selectors,
                    "latestMessageSelectors": rules.latest_message_selectors,
                    "incomingMessageSelectors": rules.incoming_message_selectors,
                    "outgoingMessageSelectors": rules.outgoing_message_selectors,
                    "messageContainerSelectors": rules.message_container_selectors,
                })
            );
        }
    }

    #[tokio::test]
    async fn registers_web_and_managed_adapters_at_startup() {
        let directory = tempfile::tempdir().unwrap();
        let manager = BotManager::open(
            directory.path().join("bots.json"),
            Arc::new(MemorySecretStore::default()),
            [],
        )
        .unwrap();
        let descriptor = BotDescriptor {
            id: String::from("web").into(),
            display_name: String::from("动态网页").into(),
            web_url: Some(String::from("https://example.test").into()),
            web_presentation: None,
            web_notification: None,
            fields: vec![WEB_URL_FIELD].into(),
        };
        let web = Arc::new(DynamicBotAdapter::web_only(descriptor.clone()));
        manager.register_adapter(web.clone()).unwrap();
        assert!(manager.register_adapter(web).is_err());
        assert_eq!(manager.descriptor("web"), Some(descriptor.clone()));
        assert_eq!(
            manager.web_url("web").as_deref(),
            Some("https://example.test")
        );
        let web_status = manager.subscribe_status("web").unwrap();
        manager.connect("web").await.unwrap();
        assert_eq!(web_status.borrow().state, BotConnectionState::LocalReady);

        let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
        let connected = tx.clone();
        manager
            .register_adapter(Arc::new(DynamicBotAdapter::new(
                BotDescriptor {
                    id: "managed".into(),
                    ..descriptor
                },
                Some(Arc::new(move |config| {
                    connected
                        .send(config.text("web_url").unwrap().to_owned())
                        .unwrap();
                    Box::pin(async { Ok(()) })
                })),
                Some(Arc::new(move || {
                    tx.send("断开".into()).unwrap();
                    Box::pin(async { Ok(()) })
                })),
            )))
            .unwrap();
        manager
            .set_config_value(
                "managed",
                "web_url",
                Some(BotConfigValue::Text("https://managed.test".into())),
            )
            .unwrap();
        let managed = manager.subscribe_status("managed").unwrap();
        manager.connect("managed").await.unwrap();
        assert_eq!(managed.borrow().state, BotConnectionState::Connected);
        assert_eq!(calls.try_recv().unwrap(), "https://managed.test");
        manager.disconnect("managed").await.unwrap();
        assert_eq!(managed.borrow().state, BotConnectionState::Disconnected);
        assert_eq!(calls.try_recv().unwrap(), "断开");
    }

    #[test]
    fn web_url_uses_a_valid_persisted_override_and_restores_the_default_on_clear() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bots.json");
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let adapter: Arc<dyn BotAdapter> = Arc::new(DotBotAdapter::new(runtime));
        let descriptor = adapter.descriptor();
        let open = || {
            BotManager::open(
                &path,
                Arc::new(MemorySecretStore::default()),
                [adapter.clone()],
            )
            .unwrap()
        };
        let manager = open();
        assert_eq!(manager.web_url("unknown"), None);
        assert_eq!(
            manager.web_url(&descriptor.id).as_deref(),
            descriptor.web_url.as_deref()
        );
        let custom = "https://example.com/assistant?view=work";
        manager
            .set_config_value(
                &descriptor.id,
                "web_url",
                Some(BotConfigValue::Text(custom.into())),
            )
            .unwrap();
        let manager = open();
        assert_eq!(manager.web_url(&descriptor.id).as_deref(), Some(custom));
        assert!(manager
            .set_config_value(
                &descriptor.id,
                "web_url",
                Some(BotConfigValue::Text("file:///tmp/preview".into()))
            )
            .is_err());
        assert_eq!(manager.web_url(&descriptor.id).as_deref(), Some(custom));
        manager
            .set_config_value(&descriptor.id, "web_url", None)
            .unwrap();
        assert_eq!(
            open().web_url(&descriptor.id).as_deref(),
            descriptor.web_url.as_deref()
        );
    }

    #[test]
    fn config_round_trips_public_values_and_routes_credentials_to_the_store() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings/bots.json");
        let secrets = Arc::new(MemorySecretStore::default());
        let adapter: Arc<dyn BotAdapter> = Arc::new(DotBotAdapter::new(Arc::new(
            TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap(),
        )));
        let manager = BotManager::open(&path, secrets.clone(), [adapter.clone()]).unwrap();
        assert_eq!(
            manager.config("dot").unwrap().values["local_port"],
            BotConfigValue::Port(0)
        );
        let tunnel_id = format!("tunnel_{}", "a".repeat(32));
        for (key, value) in [
            ("runtime_key", "secret-runtime-key"),
            ("bearer_token", "secret-bearer-token"),
            ("tunnel_id", &tunnel_id),
        ] {
            manager
                .set_config_value("dot", key, Some(BotConfigValue::Text(value.into())))
                .unwrap();
            assert_eq!(
                secrets.get(&format!("dot.{key}")).unwrap().as_deref(),
                Some(value)
            );
        }
        assert!(!path.exists());
        assert!(manager
            .set_config_value(
                "dot",
                "local_port",
                Some(BotConfigValue::Text("bad".into()))
            )
            .is_err());
        manager
            .set_config_value("dot", "local_port", Some(BotConfigValue::Port(12345)))
            .unwrap();
        let document: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            document,
            serde_json::json!({"dot": {"auto_connect": false, "local_port": 12345}})
        );

        let manager = BotManager::open(&path, secrets.clone(), [adapter]).unwrap();
        let snapshot = manager.config("dot").unwrap();
        assert_eq!(snapshot.values["local_port"], BotConfigValue::Port(12345));
        assert_eq!(
            snapshot.configured_secrets,
            [
                "bearer_token".into(),
                "runtime_key".into(),
                "tunnel_id".into()
            ]
            .into()
        );
        manager
            .set_config_value("dot", "runtime_key", None)
            .unwrap();
        assert_eq!(secrets.get("dot.runtime_key").unwrap(), None);
        assert!(!manager
            .config("dot")
            .unwrap()
            .configured_secrets
            .contains("runtime_key"));
    }
}
