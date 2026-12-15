use crate::BotError;
#[cfg(target_os = "macos")]
use security_framework::{base::Error, passwords};
use std::{collections::HashMap, sync::Mutex};

/// 以适配器和字段组成的账号名读写凭据。删除不存在的凭据视为成功。
pub trait SecretStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>, BotError>;
    fn set(&self, account: &str, value: &str) -> Result<(), BotError>;
    fn delete(&self, account: &str) -> Result<(), BotError>;
}

#[derive(Default)]
pub struct MacOsKeychainStore;

#[cfg(target_os = "macos")]
impl SecretStore for MacOsKeychainStore {
    fn get(&self, account: &str) -> Result<Option<String>, BotError> {
        read_secret(|service| passwords::get_generic_password(service, account))
    }

    fn set(&self, account: &str, value: &str) -> Result<(), BotError> {
        passwords::set_generic_password(SERVICE, account, value.as_bytes()).map_err(keychain_error)
    }

    fn delete(&self, account: &str) -> Result<(), BotError> {
        delete_secret(|service| passwords::delete_generic_password(service, account))
    }
}

#[cfg(target_os = "macos")]
const SERVICE: &str = "dev.tether.bots";
#[cfg(target_os = "macos")]
const LEGACY_SERVICE: &str = "dev.tether.brains";
#[cfg(target_os = "macos")]
const ITEM_NOT_FOUND: i32 = -25300; // Security.framework 的 errSecItemNotFound

#[cfg(target_os = "macos")]
fn read_secret(
    mut get: impl FnMut(&str) -> Result<Vec<u8>, Error>,
) -> Result<Option<String>, BotError> {
    for service in [SERVICE, LEGACY_SERVICE] {
        match get(service) {
            Ok(value) => {
                return String::from_utf8(value)
                    .map(Some)
                    .map_err(|_| BotError::SecretStorage("Keychain 凭据不是 UTF-8 文本".into()))
            }
            Err(error) if error.code() == ITEM_NOT_FOUND => continue,
            Err(error) => return Err(keychain_error(error)),
        }
    }
    Ok(None)
}

#[cfg(target_os = "macos")]
fn delete_secret(mut delete: impl FnMut(&str) -> Result<(), Error>) -> Result<(), BotError> {
    let mut remove = |service: &str| match delete(service) {
        Ok(()) => Ok(()),
        Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
        Err(error) => Err(keychain_error(error)),
    };
    // 旧凭据未能清除时，保留当前凭据，避免下一次读取回退到旧值。
    remove(LEGACY_SERVICE)?;
    remove(SERVICE)
}

#[cfg(target_os = "macos")]
fn keychain_error(error: Error) -> BotError {
    BotError::SecretStorage(format!("macOS Keychain OSStatus {}", error.code()))
}

#[cfg(not(target_os = "macos"))]
impl SecretStore for MacOsKeychainStore {
    fn get(&self, _: &str) -> Result<Option<String>, BotError> {
        Err(BotError::SecretStorage(
            "当前平台没有 macOS Keychain".into(),
        ))
    }

    fn set(&self, _: &str, _: &str) -> Result<(), BotError> {
        Err(BotError::SecretStorage(
            "当前平台没有 macOS Keychain".into(),
        ))
    }

    fn delete(&self, _: &str) -> Result<(), BotError> {
        Err(BotError::SecretStorage(
            "当前平台没有 macOS Keychain".into(),
        ))
    }
}

/// 供合成测试或临时运行时使用。
#[derive(Default)]
pub struct MemorySecretStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemorySecretStore {
    fn get(&self, account: &str) -> Result<Option<String>, BotError> {
        Ok(self.0.lock().unwrap().get(account).cloned())
    }

    fn set(&self, account: &str, value: &str) -> Result<(), BotError> {
        self.0.lock().unwrap().insert(account.into(), value.into());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), BotError> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "macos")]
    fn keychain_falls_back_only_for_missing_items_and_deletes_both() {
        let missing = || Error::from_code(ITEM_NOT_FOUND);
        let mut entries = HashMap::from([("dev.tether.brains", b"old".to_vec())]);
        let read = |entries: &HashMap<&str, Vec<u8>>| {
            read_secret(|service| entries.get(service).cloned().ok_or_else(missing)).unwrap()
        };
        assert_eq!(read(&entries).as_deref(), Some("old"));
        entries.insert("dev.tether.bots", b"new".to_vec());
        assert_eq!(read(&entries).as_deref(), Some("new"));
        assert!(read_secret(|service| {
            assert_eq!(service, SERVICE);
            Err(Error::from_code(-25293))
        })
        .is_err());
        for _ in 0..2 {
            delete_secret(|service| entries.remove(service).map(|_| ()).ok_or_else(missing))
                .unwrap();
            assert_eq!(read(&entries), None);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_legacy_delete_preserves_the_current_credential() {
        let mut entries = HashMap::from([
            (LEGACY_SERVICE, b"old".to_vec()),
            (SERVICE, b"new".to_vec()),
        ]);
        let result = delete_secret(|service| {
            if service == LEGACY_SERVICE {
                return Err(Error::from_code(-25293));
            }
            entries.remove(service);
            Ok(())
        });
        assert!(result.is_err());
        let secret = read_secret(|service| {
            entries
                .get(service)
                .cloned()
                .ok_or_else(|| Error::from_code(ITEM_NOT_FOUND))
        })
        .unwrap();
        assert_eq!(secret.as_deref(), Some("new"));
    }

    #[test]
    fn memory_store_updates_and_deletes_credentials_by_account() {
        let store = MemorySecretStore::default();
        assert_eq!(store.get("dot.runtime_key").unwrap(), None);
        store.set("dot.runtime_key", "first").unwrap();
        store.set("dot.bearer_token", "separate").unwrap();
        store.set("dot.runtime_key", "second").unwrap();
        assert_eq!(
            store.get("dot.runtime_key").unwrap().as_deref(),
            Some("second")
        );
        store.delete("dot.runtime_key").unwrap();
        store.delete("dot.runtime_key").unwrap();
        assert_eq!(store.get("dot.runtime_key").unwrap(), None);
        assert_eq!(
            store.get("dot.bearer_token").unwrap().as_deref(),
            Some("separate")
        );
    }
}
