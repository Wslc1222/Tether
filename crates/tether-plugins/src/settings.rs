//! 插件设置与运行时密钥由宿主托管，普通值和密钥使用独立存储。

use crate::{PluginManifest, SettingKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tether_core::TetherRuntime;
use thiserror::Error;

pub(crate) type Settings = BTreeMap<String, Value>;
type SettingsFile = BTreeMap<String, SavedPlugin>;

#[derive(Default, Deserialize, Serialize)]
struct SavedPlugin {
    #[serde(
        rename = "$disabled",
        default,
        skip_serializing_if = "std::ops::Not::not"
    )]
    disabled: bool,
    #[serde(
        rename = "$runtime_secrets",
        default,
        skip_serializing_if = "BTreeSet::is_empty"
    )]
    runtime_secrets: BTreeSet<String>,
    #[serde(flatten)]
    values: Settings,
}

#[derive(Debug, Error)]
pub enum PluginSettingsError {
    #[error("无法读写插件设置（{0}）")]
    Io(#[from] io::Error),
    #[error("插件设置文件 JSON 无效")]
    Json(#[from] serde_json::Error),
    #[error("无法访问插件 Keychain（{0}）")]
    Keychain(String),
    #[error("未知的插件设置 {0}")]
    UnknownField(String),
    #[error("插件设置 {0} 的值无效或缺失")]
    InvalidValue(String),
}

pub trait PluginSecretStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>, PluginSettingsError>;
    fn set(&self, account: &str, value: &str) -> Result<(), PluginSettingsError>;
    fn delete(&self, account: &str) -> Result<(), PluginSettingsError>;
}

#[derive(Default)]
pub struct MemorySecretStore(Mutex<BTreeMap<String, String>>);

impl PluginSecretStore for MemorySecretStore {
    fn get(&self, account: &str) -> Result<Option<String>, PluginSettingsError> {
        Ok(self.0.lock().unwrap().get(account).cloned())
    }

    fn set(&self, account: &str, value: &str) -> Result<(), PluginSettingsError> {
        self.0.lock().unwrap().insert(account.into(), value.into());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), PluginSettingsError> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

#[derive(Default)]
pub struct MacOsKeychainStore;

#[cfg(target_os = "macos")]
const SERVICE: &str = "dev.tether.plugins";
#[cfg(target_os = "macos")]
const ITEM_NOT_FOUND: i32 = -25300;

#[cfg(target_os = "macos")]
impl PluginSecretStore for MacOsKeychainStore {
    fn get(&self, account: &str) -> Result<Option<String>, PluginSettingsError> {
        match security_framework::passwords::get_generic_password(SERVICE, account) {
            Ok(value) => String::from_utf8(value)
                .map(Some)
                .map_err(|_| PluginSettingsError::Keychain("凭据不是 UTF-8 文本".into())),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(keychain_error(error)),
        }
    }

    fn set(&self, account: &str, value: &str) -> Result<(), PluginSettingsError> {
        security_framework::passwords::set_generic_password(SERVICE, account, value.as_bytes())
            .map_err(keychain_error)
    }

    fn delete(&self, account: &str) -> Result<(), PluginSettingsError> {
        match security_framework::passwords::delete_generic_password(SERVICE, account) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
            Err(error) => Err(keychain_error(error)),
        }
    }
}

#[cfg(target_os = "macos")]
fn keychain_error(error: security_framework::base::Error) -> PluginSettingsError {
    PluginSettingsError::Keychain(format!("OSStatus {}", error.code()))
}

#[cfg(not(target_os = "macos"))]
impl PluginSecretStore for MacOsKeychainStore {
    fn get(&self, _: &str) -> Result<Option<String>, PluginSettingsError> {
        Ok(None)
    }

    fn set(&self, _: &str, _: &str) -> Result<(), PluginSettingsError> {
        Err(PluginSettingsError::Keychain(
            "当前平台没有 macOS Keychain".into(),
        ))
    }

    fn delete(&self, _: &str) -> Result<(), PluginSettingsError> {
        Ok(())
    }
}

pub struct PluginSettingsStore {
    path: PathBuf,
    secrets: Arc<dyn PluginSecretStore>,
    pub(crate) data_dir: PathBuf,
    pub(crate) cache_dir: PathBuf,
    lock: Mutex<()>,
}

impl Default for PluginSettingsStore {
    fn default() -> Self {
        let secrets: Arc<dyn PluginSecretStore> = if env::var("TETHER_SECRET_STORE")
            .is_ok_and(|value| value.trim().eq_ignore_ascii_case("memory"))
        {
            Arc::new(MemorySecretStore::default())
        } else {
            Arc::new(MacOsKeychainStore)
        };
        if let Some(path) =
            env::var_os("TETHER_PLUGIN_SETTINGS_PATH").filter(|path| !path.is_empty())
        {
            return Self::new(PathBuf::from(path), secrets);
        }
        let data_dir = data_root();
        Self {
            path: data_dir.join("plugin-settings.json"),
            secrets,
            data_dir: data_dir.join("plugins"),
            cache_dir: cache_root().join("plugins"),
            lock: Mutex::new(()),
        }
    }
}

pub(crate) fn data_root() -> PathBuf {
    env::home_dir()
        .unwrap_or_else(env::temp_dir)
        .join(".local/share/tether")
}

pub(crate) fn cache_root() -> PathBuf {
    env::home_dir()
        .unwrap_or_else(env::temp_dir)
        .join(".cache/tether")
}

impl PluginSettingsStore {
    pub fn new(path: impl Into<PathBuf>, secrets: Arc<dyn PluginSecretStore>) -> Self {
        let path = path.into();
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        Self {
            data_dir: parent.join("plugin-data"),
            cache_dir: parent.join("plugin-cache"),
            path,
            secrets,
            lock: Mutex::new(()),
        }
    }

    fn read(&self) -> Result<SettingsFile, PluginSettingsError> {
        match fs::read(&self.path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(SettingsFile::new()),
            Err(error) => Err(error.into()),
        }
    }

    fn write(&self, file: &SettingsFile) -> Result<(), PluginSettingsError> {
        let parent = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let mut output = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(output.as_file_mut(), file)?;
        output.persist(&self.path).map_err(|error| error.error)?;
        Ok(())
    }

    pub(crate) fn load(
        &self,
        manifest: &PluginManifest,
    ) -> Result<(bool, Settings), PluginSettingsError> {
        let _lock = self.lock.lock().unwrap();
        let file = self.read()?;
        let saved = file.get(&manifest.id);
        Ok((
            saved.is_none_or(|saved| !saved.disabled),
            self.effective(manifest, saved.map(|saved| &saved.values))?,
        ))
    }

    pub(crate) fn remove(&self, manifest: &PluginManifest) -> Result<(), PluginSettingsError> {
        let _lock = self.lock.lock().unwrap();
        let mut file = self.read()?;
        for field in manifest.settings.iter().filter(|field| field.secret) {
            self.secrets
                .delete(&format!("plugin:{}:{}", manifest.id, field.key))?;
        }
        if let Some(saved) = file.remove(&manifest.id) {
            for key in saved.runtime_secrets {
                self.secrets
                    .delete(&format!("plugin:{}:runtime:{key}", manifest.id))?;
            }
            self.write(&file)?;
        }
        Ok(())
    }

    pub(crate) fn set_enabled(
        &self,
        plugin_id: &str,
        enabled: bool,
    ) -> Result<(), PluginSettingsError> {
        let _lock = self.lock.lock().unwrap();
        let mut file = self.read()?;
        let saved = file.entry(plugin_id.to_owned()).or_default();
        let disabled = !enabled;
        if saved.disabled != disabled {
            saved.disabled = disabled;
            self.write(&file)?;
        }
        Ok(())
    }

    pub(crate) fn runtime_secret_get(
        &self,
        plugin_id: &str,
        key: &str,
    ) -> Result<Option<String>, PluginSettingsError> {
        self.secrets.get(&format!("plugin:{plugin_id}:runtime:{key}"))
    }

    pub(crate) fn runtime_secret_set(
        &self,
        plugin_id: &str,
        key: &str,
        value: &str,
    ) -> Result<(), PluginSettingsError> {
        let _lock = self.lock.lock().unwrap();
        self.secrets
            .set(&format!("plugin:{plugin_id}:runtime:{key}"), value)?;
        let mut file = self.read()?;
        let saved = file.entry(plugin_id.to_owned()).or_default();
        if saved.runtime_secrets.insert(key.to_owned()) {
            self.write(&file)?;
        }
        Ok(())
    }

    pub(crate) fn runtime_secret_delete(
        &self,
        plugin_id: &str,
        key: &str,
    ) -> Result<(), PluginSettingsError> {
        let _lock = self.lock.lock().unwrap();
        self.secrets
            .delete(&format!("plugin:{plugin_id}:runtime:{key}"))?;
        let mut file = self.read()?;
        if let Some(saved) = file.get_mut(plugin_id) {
            if saved.runtime_secrets.remove(key) {
                self.write(&file)?;
            }
        }
        Ok(())
    }

    pub(crate) fn runtime_secret_list(
        &self,
        plugin_id: &str,
    ) -> Result<Vec<String>, PluginSettingsError> {
        let _lock = self.lock.lock().unwrap();
        let file = self.read()?;
        Ok(file
            .get(plugin_id)
            .map(|saved| saved.runtime_secrets.iter().cloned().collect())
            .unwrap_or_default())
    }

    fn effective(
        &self,
        manifest: &PluginManifest,
        saved: Option<&Settings>,
    ) -> Result<Settings, PluginSettingsError> {
        let mut settings = Settings::new();
        for field in &manifest.settings {
            let value = if field.secret {
                self.secrets
                    .get(&format!("plugin:{}:{}", manifest.id, field.key))?
                    .map(Value::String)
            } else {
                saved
                    .and_then(|values| values.get(&field.key))
                    .filter(|value| field.accepts(value))
                    .cloned()
                    .or_else(|| field.default.clone())
            };
            if let Some(value) = value {
                settings.insert(field.key.clone(), value);
            }
        }
        Ok(settings)
    }

    pub(crate) fn update(
        &self,
        manifest: &PluginManifest,
        runtime: &TetherRuntime,
        updates: Settings,
        clear: Option<&str>,
    ) -> Result<Settings, PluginSettingsError> {
        let _lock = self.lock.lock().unwrap();
        let mut file = self.read()?;
        let saved = &mut file.entry(manifest.id.clone()).or_default().values;
        let mut effective = self.effective(manifest, Some(saved))?;
        let mut secret_changes = Vec::new();
        let mut file_changed = false;
        for (key, value) in updates
            .into_iter()
            .chain(clear.map(|key| (key.into(), Value::Null)))
        {
            let field = manifest
                .settings
                .iter()
                .find(|field| field.key == key)
                .ok_or_else(|| PluginSettingsError::UnknownField(key.clone()))?;
            if clear.is_none()
                && (!field.accepts(&value)
                    || match field.kind {
                        SettingKind::Runner => !runtime
                            .runners()
                            .iter()
                            .any(|runner| value.as_str() == Some(&runner.id)),
                        SettingKind::Workspace => !runtime
                            .list_workspaces()
                            .map_err(io::Error::other)?
                            .iter()
                            .any(|workspace| value.as_str() == Some(&workspace.id)),
                        _ => false,
                    })
            {
                return Err(PluginSettingsError::InvalidValue(key));
            }
            if field.secret {
                secret_changes.push((
                    format!("plugin:{}:{key}", manifest.id),
                    effective
                        .get(&key)
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    value.as_str().map(str::to_owned),
                ));
                file_changed |= saved.remove(&key).is_some();
            } else if clear.is_some() {
                file_changed |= saved.remove(&key).is_some();
            } else {
                file_changed |= saved.insert(key.clone(), value.clone()).as_ref() != Some(&value);
            }
            if clear.is_some() {
                effective.remove(&key);
                if let Some(default) = &field.default {
                    effective.insert(key, default.clone());
                }
            } else {
                effective.insert(key, value);
            }
        }
        if clear.is_none() {
            for field in &manifest.settings {
                if field.required
                    && !effective
                        .get(&field.key)
                        .is_some_and(|value| field.accepts(value))
                {
                    return Err(PluginSettingsError::InvalidValue(field.key.clone()));
                }
            }
        }

        let write_secret = |account: &str, value: Option<&str>| match value {
            Some(value) => self.secrets.set(account, value),
            None => self.secrets.delete(account),
        };
        let mut applied = 0;
        let result = (|| {
            for (account, _, value) in &secret_changes {
                write_secret(account, value.as_deref())?;
                applied += 1;
            }
            if file_changed {
                self.write(&file)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            for (account, original, _) in secret_changes[..applied].iter().rev() {
                write_secret(account, original.as_deref())?;
            }
            return Err(error);
        }
        Ok(effective)
    }
}

pub(crate) fn visible_settings(manifest: &PluginManifest, effective: &Settings) -> Settings {
    let mut visible = effective.clone();
    for field in manifest.settings.iter().filter(|field| field.secret) {
        visible.insert(
            field.key.clone(),
            Value::Bool(effective.contains_key(&field.key)),
        );
    }
    visible
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_keep_preview_secrets_in_memory() {
        const ISOLATED: &str = "TETHER_TEST_PLUGIN_SECRETS_ISOLATED";
        if env::var_os(ISOLATED).is_none() {
            let directory = tempfile::tempdir().unwrap();
            let output = std::process::Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "settings::tests::default_settings_keep_preview_secrets_in_memory",
                ])
                .env(ISOLATED, "1")
                .env("TETHER_SECRET_STORE", " \tMeMoRy ")
                .env(
                    "TETHER_PLUGIN_SETTINGS_PATH",
                    directory.path().join("plugin-settings.json"),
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

        let store = PluginSettingsStore::default();
        let plugin = store
            .path
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap();
        let secret = "preview-test-credential";
        store.runtime_secret_set(plugin, "token", secret).unwrap();
        assert_eq!(
            store
                .runtime_secret_get(plugin, "token")
                .unwrap()
                .as_deref(),
            Some(secret)
        );
        assert!(!fs::read_to_string(&store.path).unwrap().contains(secret));
        let reopened_secret = PluginSettingsStore::default()
            .runtime_secret_get(plugin, "token")
            .unwrap();
        store.runtime_secret_delete(plugin, "token").unwrap();
        assert_eq!(store.runtime_secret_get(plugin, "token").unwrap(), None);
        assert_eq!(reopened_secret, None);
    }
}
