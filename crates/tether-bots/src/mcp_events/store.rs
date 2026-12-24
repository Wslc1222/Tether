use super::*;
use crate::SecretStore;
use std::{fs, io, path::PathBuf, sync::RwLock};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Metadata {
    pub id: String,
    #[serde(default)]
    pub instance_id: String,
    #[serde(flatten)]
    pub owner: SubscriptionPrincipal,
    pub event_name: String,
    pub arguments: Arguments,
    pub arguments_canonical: String,
    pub callback_host: String,
    pub callback_url_hash: String,
    pub version: u64,
    pub refresh_before_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct Credentials {
    pub callback_url: String,
    pub secret: String,
    pub previous_secret: Option<(String, i64)>,
    pub version: u64,
}
#[derive(Default, Clone)]
pub(super) struct Records {
    pub entries: BTreeMap<String, Metadata>,
    pub keys: BTreeMap<String, Credentials>,
}

// 写事务在阻塞池串行执行。网络请求与投递快照不占用写事务锁。
pub(crate) struct SubscriptionStore {
    #[cfg(test)]
    pub(crate) test_receiver: std::sync::OnceLock<url::Url>,
    path: PathBuf,
    account: String,
    secrets: Arc<dyn SecretStore>,
    writer: Mutex<bool>,
    pub(super) records: RwLock<Records>,
    bindings: Mutex<BTreeMap<String, CancellationToken>>,
}
type StorageResult<T> = Result<T, &'static str>;
const STORAGE: &str = "订阅存储失败";
impl SubscriptionStore {
    pub(crate) fn new(path: PathBuf, secrets: Arc<dyn SecretStore>) -> Arc<Self> {
        let account = format!(
            "mcp_event_secrets.{}",
            hash(path.as_os_str().as_encoded_bytes())
        );
        Arc::new(Self {
            #[cfg(test)]
            test_receiver: Default::default(),
            path,
            account,
            secrets,
            writer: Mutex::default(),
            records: RwLock::default(),
            bindings: Mutex::default(),
        })
    }
    pub(crate) fn binding(&self, bot: &str) -> CancellationToken {
        self.bindings
            .lock()
            .unwrap()
            .entry(bot.into())
            .or_default()
            .clone()
    }
    pub(crate) fn invalidate(self: &Arc<Self>, bot: &str) {
        if let Some(token) = self.bindings.lock().unwrap().remove(bot) {
            token.cancel();
        }
        let id = bot.to_owned();
        self.background(move |s| {
            s.entries.retain(|_, m| m.owner.bot_id != id);
            Ok(())
        });
    }
    pub(crate) fn reconcile(self: &Arc<Self>) {
        self.background(|_| Ok(()))
    }
    pub(crate) fn revoke_principal(&self, bot: &str, principal: &str) -> StorageResult<()> {
        self.commit(|s| {
            s.entries
                .retain(|_, m| m.owner.bot_id != bot || m.owner.principal_id != principal);
            Ok(())
        })
    }
    fn background(
        self: &Arc<Self>,
        change: impl FnOnce(&mut Records) -> StorageResult<()> + Send + 'static,
    ) {
        let store = self.clone();
        let run = move || {
            if store.commit(change).is_err() {
                eprintln!("MCP 事件订阅清理失败");
            }
        };
        // 桌面宿主可从 Tokio 运行时之外同步打开 BotManager。
        static BLOCKING: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| {
                tokio::runtime::Builder::new_current_thread()
                    .build()
                    .expect("无法启动订阅存储阻塞池")
            });
        let handle =
            tokio::runtime::Handle::try_current().unwrap_or_else(|_| BLOCKING.handle().clone());
        handle.spawn_blocking(run);
    }
    pub(super) async fn update<T: Send + 'static>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut Records) -> StorageResult<T> + Send + 'static,
    ) -> StorageResult<T> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.commit(change))
            .await
            .map_err(|_| STORAGE)?
    }
    pub(super) fn commit<T>(
        &self,
        change: impl FnOnce(&mut Records) -> StorageResult<T>,
    ) -> StorageResult<T> {
        let mut loaded = self.writer.lock().unwrap();
        let mut records = if *loaded {
            self.records.read().unwrap().clone()
        } else {
            let entries = match fs::read(&self.path) {
                Ok(raw) => serde_json::from_slice(&raw).map_err(|_| STORAGE)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
                Err(_) => return Err(STORAGE),
            };
            let keys = self
                .secrets
                .get(&self.account)
                .map_err(|_| STORAGE)?
                .map(|v| serde_json::from_str(&v))
                .transpose()
                .map_err(|_| STORAGE)?
                .unwrap_or_default();
            Records { entries, keys }
        };
        let old_keys = records.keys.clone();
        let old_metadata = serde_json::to_vec(&records.entries).map_err(|_| STORAGE)?;
        let now = now();
        records.entries.retain(|id, m| {
            m.refresh_before_ms > now
                && id == &m.id
                && records.keys.get(id).is_some_and(|k| {
                    k.version == m.version && hash(&k.callback_url) == m.callback_url_hash
                })
        });
        // 旧版元数据在首次对账时补齐代际，并随本次事务持久化。
        for entry in records.entries.values_mut() {
            if entry.instance_id.is_empty() {
                entry.instance_id = Uuid::new_v4().to_string();
            }
        }
        let result = change(&mut records)?;
        records.keys.retain(|id, k| {
            if k.previous_secret
                .as_ref()
                .is_some_and(|(_, end)| *end <= now)
            {
                k.previous_secret = None;
            }
            records.entries.contains_key(id)
        });
        let save = |keys: &BTreeMap<String, Credentials>| {
            if keys.is_empty() {
                self.secrets.delete(&self.account)
            } else {
                self.secrets.set(
                    &self.account,
                    &serde_json::to_string(keys).map_err(|_| STORAGE)?,
                )
            }
            .map_err(|_| STORAGE)
        };
        let bytes = serde_json::to_vec(&records.entries).map_err(|_| STORAGE)?;
        if old_keys != records.keys {
            save(&records.keys)?;
        }
        if bytes != old_metadata {
            let persist = || -> io::Result<()> {
                use std::io::Write;
                let parent = self
                    .path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| std::path::Path::new("."));
                fs::create_dir_all(parent)?;
                let mut file = tempfile::NamedTempFile::new_in(parent)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    file.as_file()
                        .set_permissions(fs::Permissions::from_mode(0o600))?;
                }
                file.write_all(&bytes)?;
                file.as_file().sync_all()?;
                file.persist(&self.path)?;
                Ok(())
            };
            if persist().is_err() {
                if old_keys != records.keys {
                    save(&old_keys)?;
                }
                return Err(STORAGE);
            }
        }
        *self.records.write().unwrap() = records;
        *loaded = true;
        Ok(result)
    }
    pub(super) async fn remove_if_matches(
        self: &Arc<Self>,
        id: String,
        instance_id: String,
        version: u64,
    ) -> StorageResult<()> {
        self.update(move |s| {
            if s.entries
                .get(&id)
                .is_some_and(|m| m.instance_id == instance_id && m.version == version)
            {
                s.entries.remove(&id);
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemorySecretStore;
    #[tokio::test]
    async fn failed_rename_rolls_back_create_and_refresh_and_reopen_reconciles() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("subscriptions.json");
        let secrets = Arc::new(MemorySecretStore::default());
        let store = SubscriptionStore::new(path.clone(), secrets.clone());
        store.update(|_| Ok(())).await.unwrap();
        let write = |version| {
            move |s: &mut Records| {
                let url = "https://events.example/callback";
                for id in ["live", "orphan", "missing", "expired"] {
                    let metadata = Metadata {
                        id: id.into(),
                        instance_id: Uuid::new_v4().to_string(),
                        owner: SubscriptionPrincipal {
                            bot_id: "test".into(),
                            principal_id: "owner".into(),
                        },
                        event_name: "probe.done".into(),
                        arguments: Arguments::new(),
                        arguments_canonical: "{}".into(),
                        callback_host: "events.example".into(),
                        callback_url_hash: hash(url),
                        version,
                        refresh_before_ms: now() + 60000,
                        created_at_ms: now(),
                        updated_at_ms: now(),
                    };
                    s.entries.insert(id.into(), metadata);
                    s.keys.insert(
                        id.into(),
                        Credentials {
                            callback_url: url.into(),
                            secret: format!("whsec_{}", STANDARD.encode([version as u8; 32])),
                            previous_secret: None,
                            version,
                        },
                    );
                }
                Ok(())
            }
        };
        fs::create_dir(&path).unwrap();
        assert!(store.update(write(1)).await.is_err());
        assert!(secrets.get(&store.account).unwrap().is_none());
        fs::remove_dir(&path).unwrap();
        store.update(write(1)).await.unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let original = secrets.get(&store.account).unwrap().unwrap();
        let mut entries: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(store.update(write(2)).await.is_err());
        assert_eq!(secrets.get(&store.account).unwrap().unwrap(), original);
        assert_eq!(store.records.read().unwrap().entries["live"].version, 1);
        fs::remove_dir(&path).unwrap();
        entries.as_object_mut().unwrap().remove("orphan");
        entries["live"]
            .as_object_mut()
            .unwrap()
            .remove("instance_id");
        entries["expired"]["refresh_before_ms"] = json!(0);
        fs::write(&path, entries.to_string()).unwrap();
        let mut keys: Value = serde_json::from_str(&original).unwrap();
        keys.as_object_mut().unwrap().remove("missing");
        secrets.set(&store.account, &keys.to_string()).unwrap();
        let reopened = SubscriptionStore::new(path.clone(), secrets.clone());
        reopened.update(|_| Ok(())).await.unwrap();
        for raw in [
            fs::read_to_string(&path).unwrap(),
            secrets.get(&store.account).unwrap().unwrap(),
        ] {
            let contents: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(contents.as_object().unwrap().len(), 1);
            assert!(contents.get("live").is_some());
        }
        let disk: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let instance = disk["live"]["instance_id"].as_str().unwrap();
        assert!(Uuid::parse_str(instance).is_ok());
        reopened
            .remove_if_matches("live".into(), instance.into(), 1)
            .await
            .unwrap();
        assert!(secrets.get(&store.account).unwrap().is_none());
    }
}
