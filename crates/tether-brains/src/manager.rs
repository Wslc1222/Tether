use crate::{
    BrainAdapter, BrainError, BrainStatus, DotBrainAdapter, GrokBrainAdapter, MacOsKeychainStore,
    SecretStore,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tether_core::TetherRuntime;
use tokio::{sync::watch, task::JoinSet};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BrainConfigFieldKind {
    Text,
    Port,
    WebUrl,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum BrainConfigValue {
    Text(String),
    Port(u16),
}

#[derive(Debug, Serialize)]
pub struct BrainConfigField {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: BrainConfigFieldKind,
    /// 密钥使用 Text 类型渲染密码框，读取时仅返回是否已配置。
    pub secret: bool,
    pub required: bool,
    pub default: Option<BrainConfigValue>,
}

impl BrainConfigField {
    fn accepts(&self, value: &BrainConfigValue) -> bool {
        match (self.kind, value) {
            (BrainConfigFieldKind::Text, BrainConfigValue::Text(_))
            | (BrainConfigFieldKind::Port, BrainConfigValue::Port(_)) => true,
            (BrainConfigFieldKind::WebUrl, BrainConfigValue::Text(value)) => {
                Url::parse(value.trim()).is_ok_and(|url| {
                    matches!(url.scheme(), "http" | "https")
                        && url.has_host()
                        && url.username().is_empty()
                        && url.password().is_none()
                })
            }
            _ => false,
        }
    }
}

pub(crate) const WEB_URL_FIELD: BrainConfigField = BrainConfigField {
    id: "web_url",
    label: "大脑网页入口 URL（选填）",
    kind: BrainConfigFieldKind::WebUrl,
    secret: false,
    required: false,
    default: None,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrainWebPresentation {
    /// 与入口同源的路由命名空间，以斜杠结尾。
    pub route_prefix: Option<&'static str>,
    pub excluded_routes: &'static [&'static str],
    pub target: &'static str,
    pub content: &'static str,
    pub required: &'static [&'static str],
    pub flush_overlay: Option<&'static str>,
    pub collapse_variable: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct BrainDescriptor {
    pub id: &'static str,
    pub display_name: &'static str,
    pub web_url: Option<&'static str>,
    pub web_presentation: Option<BrainWebPresentation>,
    pub web_notification: Option<BrainWebNotification>,
    pub fields: &'static [BrainConfigField],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrainWebNotification {
    /// 标记网页正在生成回复的 DOM 选择器，留空时使用宿主通用规则。
    pub busy_selectors: &'static [&'static str],
    /// 提取最新回复摘要的 DOM 选择器，留空时使用宿主通用规则。
    pub latest_message_selectors: &'static [&'static str],
    /// 明确标记对方消息的 DOM 选择器。
    pub incoming_message_selectors: &'static [&'static str],
    /// 明确标记用户自发消息的 DOM 选择器。
    pub outgoing_message_selectors: &'static [&'static str],
    /// 按优先顺序查找主消息区的 DOM 选择器。
    pub message_container_selectors: &'static [&'static str],
}

type ConfigValues = BTreeMap<String, BrainConfigValue>;
type PersistedSettings = BTreeMap<String, PersistedBrainSettings>;

#[derive(Clone, Default, Deserialize, Serialize)]
struct PersistedBrainSettings {
    #[serde(default)]
    auto_connect: bool,
    #[serde(flatten)]
    values: ConfigValues,
}

#[derive(Debug, Serialize)]
pub struct BrainConfigSnapshot {
    pub values: BTreeMap<String, BrainConfigValue>,
    pub configured_secrets: BTreeSet<String>,
}

/// 交给适配器的配置快照。凭据只能按字段读取。
pub struct BrainConfig {
    values: ConfigValues,
    secrets: BTreeMap<&'static str, String>,
}

impl BrainConfig {
    pub fn text(&self, field: &str) -> Option<&str> {
        match self.values.get(field)? {
            BrainConfigValue::Text(value) => Some(value),
            _ => None,
        }
    }

    pub fn port(&self, field: &str) -> Option<u16> {
        match self.values.get(field)? {
            BrainConfigValue::Port(value) => Some(*value),
            _ => None,
        }
    }

    pub fn secret(&self, field: &str) -> Option<&str> {
        self.secrets.get(field).map(String::as_str)
    }
}

pub struct BrainManager {
    config_path: PathBuf,
    settings: Mutex<PersistedSettings>,
    secrets: Arc<dyn SecretStore>,
    adapters: BTreeMap<&'static str, ManagedBrain>,
}

struct ManagedBrain {
    adapter: Arc<dyn BrainAdapter>,
    transition: tokio::sync::Mutex<()>,
}

impl BrainManager {
    pub fn open_default(runtime: Arc<TetherRuntime>) -> Result<Self, BrainError> {
        let adapters: [Arc<dyn BrainAdapter>; 2] = [
            Arc::new(DotBrainAdapter::new(runtime.clone())),
            Arc::new(GrokBrainAdapter::new(runtime)),
        ];
        Self::open(
            Self::default_config_path()?,
            Arc::new(MacOsKeychainStore),
            adapters,
        )
    }

    pub fn default_config_path() -> Result<PathBuf, BrainError> {
        env::var_os("TETHER_BRAINS_CONFIG_PATH")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::home_dir().map(|home| home.join(".local/share/tether/brains.json")))
            .ok_or_else(|| BrainError::ConfigStorage("无法确定 Tether 配置目录".into()))
    }

    pub fn open(
        config_path: impl Into<PathBuf>,
        secrets: Arc<dyn SecretStore>,
        adapters: impl IntoIterator<Item = Arc<dyn BrainAdapter>>,
    ) -> Result<Self, BrainError> {
        let config_path = config_path.into();
        let adapters: BTreeMap<_, _> = adapters
            .into_iter()
            .map(|adapter| {
                (
                    adapter.descriptor().id,
                    ManagedBrain {
                        adapter,
                        transition: tokio::sync::Mutex::new(()),
                    },
                )
            })
            .collect();
        let mut settings: PersistedSettings = match fs::read(&config_path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                BrainError::ConfigStorage(format!(
                    "JSON 格式错误（第 {} 行，第 {} 列）",
                    error.line(),
                    error.column()
                ))
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(config_io(error)),
        };
        settings.retain(|id, settings| {
            let Some(brain) = adapters.get(id.as_str()) else {
                return false;
            };
            settings.values.retain(|key, value| {
                brain
                    .adapter
                    .descriptor()
                    .fields
                    .iter()
                    .any(|field| field.id == key && !field.secret && field.accepts(value))
            });
            true
        });
        Ok(Self {
            config_path,
            settings: Mutex::new(settings),
            secrets,
            adapters,
        })
    }

    pub fn descriptors(&self) -> Vec<&'static BrainDescriptor> {
        self.adapters
            .values()
            .map(|brain| brain.adapter.descriptor())
            .collect()
    }

    /// 解析网页入口，无需访问钥匙串或连接适配器。
    pub fn web_url(&self, id: &str) -> Option<String> {
        let default = self.adapters.get(id)?.adapter.descriptor().web_url?;
        let settings = self.settings.lock().unwrap();
        match settings
            .get(id)
            .and_then(|settings| settings.values.get(WEB_URL_FIELD.id))
        {
            Some(BrainConfigValue::Text(url)) => Some(url.trim().to_owned()),
            _ => Some(default.to_owned()),
        }
    }

    pub fn statuses(&self) -> Vec<BrainStatus> {
        self.adapters
            .values()
            .map(|brain| brain.adapter.status())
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
    pub fn subscribe_status(&self, id: &str) -> Result<watch::Receiver<BrainStatus>, BrainError> {
        Ok(self.brain(id)?.adapter.subscribe_status())
    }

    pub fn config(&self, id: &str) -> Result<BrainConfigSnapshot, BrainError> {
        let descriptor = self.brain(id)?.adapter.descriptor();
        let mut configured_secrets = BTreeSet::new();
        for field in descriptor.fields.iter().filter(|field| field.secret) {
            if self.secrets.get(&format!("{id}.{}", field.id))?.is_some() {
                configured_secrets.insert(field.id.into());
            }
        }
        Ok(BrainConfigSnapshot {
            values: self.values(descriptor),
            configured_secrets,
        })
    }

    /// 更新单个设置字段。传入 None 时清除该设置，恢复默认值或删除凭据。
    pub fn set_config_value(
        &self,
        id: &str,
        field_id: &str,
        value: Option<BrainConfigValue>,
    ) -> Result<(), BrainError> {
        let field = self
            .brain(id)?
            .adapter
            .descriptor()
            .fields
            .iter()
            .find(|field| field.id == field_id)
            .ok_or_else(|| BrainError::InvalidConfig("未知配置字段".into()))?;
        if field.secret {
            let account = format!("{id}.{field_id}");
            return match value {
                Some(BrainConfigValue::Text(value)) if !value.trim().is_empty() => {
                    self.secrets.set(&account, &value)
                }
                None => self.secrets.delete(&account),
                _ => Err(BrainError::InvalidConfig(format!(
                    "{}需要非空文本",
                    field.label
                ))),
            };
        }
        if value.as_ref().is_some_and(|value| !field.accepts(value)) {
            let message = if field.kind == BrainConfigFieldKind::WebUrl {
                "大脑网页入口须为不含账号或密码的 HTTP 或 HTTPS 地址".into()
            } else {
                format!("{}类型不正确", field.label)
            };
            return Err(BrainError::InvalidConfig(message));
        }
        self.update_settings(|settings| {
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
        })
    }

    fn update_settings(
        &self,
        update: impl FnOnce(&mut PersistedSettings) -> bool,
    ) -> Result<(), BrainError> {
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
            .map_err(|_| BrainError::ConfigStorage("无法写入配置 JSON".into()))?;
        file.persist(&self.config_path)
            .map_err(|error| config_io(error.error))?;
        *settings = next;
        Ok(())
    }

    pub async fn connect(&self, id: &str) -> Result<(), BrainError> {
        let brain = self.brain(id)?;
        // 凭据读取期间收到的断开操作也按同一适配器的操作顺序执行。
        let _transition = brain.transition.lock().await;
        let adapter = brain.adapter.clone();
        let descriptor = adapter.descriptor();
        let values = self.values(descriptor);
        let store = self.secrets.clone();
        let config = tokio::task::spawn_blocking(move || {
            let mut secrets = BTreeMap::new();
            for field in descriptor.fields {
                let configured = if field.secret {
                    if let Some(value) = store.get(&format!("{}.{}", descriptor.id, field.id))? {
                        secrets.insert(field.id, value);
                        true
                    } else {
                        false
                    }
                } else {
                    values.contains_key(field.id)
                };
                if field.required && !configured {
                    return Err(BrainError::InvalidConfig(format!("缺少{}", field.label)));
                }
            }
            Ok(BrainConfig { values, secrets })
        })
        .await
        .map_err(|_| BrainError::SecretStorage("凭据读取任务异常退出".into()))??;
        adapter.clone().connect(config).await?;
        if let Err(error) = self.set_auto_connect(id, true) {
            let _ = adapter.disconnect().await;
            return Err(error);
        }
        Ok(())
    }

    pub async fn disconnect(&self, id: &str) -> Result<(), BrainError> {
        let brain = self.brain(id)?;
        let _transition = brain.transition.lock().await;
        let saved = self.set_auto_connect(id, false);
        let disconnected = brain.adapter.disconnect().await;
        saved.and(disconnected)
    }

    /// 由应用在启停请求收尾后调用，保留每个大脑的自动重连设置。
    pub async fn disconnect_all_for_shutdown(&self) {
        let mut disconnects = JoinSet::new();
        for brain in self.adapters.values() {
            let adapter = brain.adapter.clone();
            disconnects.spawn(async move {
                let _ = adapter.disconnect().await;
            });
        }
        while disconnects.join_next().await.is_some() {}
    }

    fn set_auto_connect(&self, id: &str, enabled: bool) -> Result<(), BrainError> {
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

    fn brain(&self, id: &str) -> Result<&ManagedBrain, BrainError> {
        self.adapters
            .get(id)
            .ok_or_else(|| BrainError::InvalidConfig("未知大脑适配器".into()))
    }

    fn values(&self, descriptor: &BrainDescriptor) -> ConfigValues {
        let settings = self.settings.lock().unwrap();
        let saved = settings.get(descriptor.id);
        descriptor
            .fields
            .iter()
            .filter(|field| !field.secret)
            .filter_map(|field| {
                saved
                    .and_then(|settings| settings.values.get(field.id))
                    .or(field.default.as_ref())
                    .map(|value| (field.id.into(), value.clone()))
            })
            .collect()
    }
}

fn config_io(error: io::Error) -> BrainError {
    BrainError::ConfigStorage(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemorySecretStore;
    use tether_core::SqliteStore;

    #[test]
    fn brain_web_presentation_serializes_in_camel_case() {
        let json = serde_json::to_value(BrainWebPresentation {
            route_prefix: None,
            excluded_routes: &[],
            target: "aside",
            content: "main",
            required: &[],
            flush_overlay: Some(".overlay"),
            collapse_variable: Some("--rail-width"),
        })
        .unwrap();
        assert_eq!(json["flushOverlay"], ".overlay");
        assert_eq!(json["collapseVariable"], "--rail-width");
        assert!(json.get("flush_overlay").is_none());
        assert!(json.get("collapse_variable").is_none());
    }

    #[test]
    fn open_default_exposes_dot_and_grok() {
        const ISOLATED: &str = "TETHER_TEST_DEFAULT_BRAINS_ISOLATED";
        if env::var_os(ISOLATED).is_none() {
            let directory = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "manager::tests::open_default_exposes_dot_and_grok",
                ])
                .env(ISOLATED, "1")
                .env(
                    "TETHER_BRAINS_CONFIG_PATH",
                    directory.path().join("brains.json"),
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
        let manager = BrainManager::open_default(runtime).unwrap();
        let descriptors = manager.descriptors();
        assert_eq!(
            descriptors
                .iter()
                .map(|brain| (brain.id, brain.display_name))
                .collect::<Vec<_>>(),
            [("dot", "OpenAI Dot"), ("grok", "Grok Bot")]
        );
        let fields = descriptors[1].fields;
        assert_eq!(
            fields.iter().map(|field| field.id).collect::<Vec<_>>(),
            [
                "public_base_url",
                "local_port",
                "bearer_token",
                "tunnel_command",
                "web_url",
            ]
        );
        assert_eq!(fields[1].default, Some(BrainConfigValue::Port(0)));
        assert!(fields[2].secret && fields[2].required);
        assert_eq!(
            manager.web_url("dot").as_deref(),
            Some("https://chatgpt.com/dots/home")
        );
        assert_eq!(manager.web_url("grok").as_deref(), Some("https://grok.com"));
        assert_eq!(descriptors[1].web_presentation, None);
        for (descriptor, busy, latest) in [
            (
                descriptors[0],
                "button[data-testid='stop-button']",
                "[data-message-author-role='assistant']",
            ),
            (
                descriptors[1],
                "[aria-busy='true']",
                "[data-testid*='message' i]",
            ),
        ] {
            let json = serde_json::to_value(descriptor).unwrap();
            let rules = descriptor.web_notification.unwrap();
            assert!(rules.busy_selectors.contains(&busy));
            assert!(rules.latest_message_selectors.contains(&latest));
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

    #[test]
    fn web_url_uses_a_valid_persisted_override_and_restores_the_default_on_clear() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("brains.json");
        let runtime = Arc::new(TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap());
        let adapter: Arc<dyn BrainAdapter> = Arc::new(DotBrainAdapter::new(runtime));
        let descriptor = adapter.descriptor();
        let open = || {
            BrainManager::open(
                &path,
                Arc::new(MemorySecretStore::default()),
                [adapter.clone()],
            )
            .unwrap()
        };
        let manager = open();
        assert_eq!(manager.web_url("unknown"), None);
        assert_eq!(
            manager.web_url(descriptor.id).as_deref(),
            descriptor.web_url
        );
        let custom = "https://example.com/assistant?view=work";
        manager
            .set_config_value(
                descriptor.id,
                "web_url",
                Some(BrainConfigValue::Text(custom.into())),
            )
            .unwrap();
        let manager = open();
        assert_eq!(manager.web_url(descriptor.id).as_deref(), Some(custom));
        assert!(manager
            .set_config_value(
                descriptor.id,
                "web_url",
                Some(BrainConfigValue::Text("file:///tmp/preview".into()))
            )
            .is_err());
        assert_eq!(manager.web_url(descriptor.id).as_deref(), Some(custom));
        manager
            .set_config_value(descriptor.id, "web_url", None)
            .unwrap();
        assert_eq!(open().web_url(descriptor.id).as_deref(), descriptor.web_url);
    }

    #[test]
    fn config_round_trips_public_values_and_routes_credentials_to_the_store() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings/brains.json");
        let secrets = Arc::new(MemorySecretStore::default());
        let adapter: Arc<dyn BrainAdapter> = Arc::new(DotBrainAdapter::new(Arc::new(
            TetherRuntime::new(SqliteStore::open_in_memory().unwrap()).unwrap(),
        )));
        let manager = BrainManager::open(&path, secrets.clone(), [adapter.clone()]).unwrap();
        assert_eq!(
            manager.config("dot").unwrap().values["local_port"],
            BrainConfigValue::Port(0)
        );
        let tunnel_id = format!("tunnel_{}", "a".repeat(32));
        for (key, value) in [
            ("runtime_key", "secret-runtime-key"),
            ("bearer_token", "secret-bearer-token"),
            ("tunnel_id", &tunnel_id),
        ] {
            manager
                .set_config_value("dot", key, Some(BrainConfigValue::Text(value.into())))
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
                Some(BrainConfigValue::Text("bad".into()))
            )
            .is_err());
        manager
            .set_config_value("dot", "local_port", Some(BrainConfigValue::Port(12345)))
            .unwrap();
        let document: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            document,
            serde_json::json!({"dot": {"auto_connect": false, "local_port": 12345}})
        );

        let manager = BrainManager::open(&path, secrets.clone(), [adapter]).unwrap();
        let snapshot = manager.config("dot").unwrap();
        assert_eq!(snapshot.values["local_port"], BrainConfigValue::Port(12345));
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
