use crate::BrainError;
use std::{collections::HashMap, sync::Mutex};

/// 以适配器和字段组成的账号名读写凭据。删除不存在的凭据视为成功。
pub trait SecretStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>, BrainError>;
    fn set(&self, account: &str, value: &str) -> Result<(), BrainError>;
    fn delete(&self, account: &str) -> Result<(), BrainError>;
}

#[derive(Default)]
pub struct MacOsKeychainStore;

#[cfg(target_os = "macos")]
impl SecretStore for MacOsKeychainStore {
    fn get(&self, account: &str) -> Result<Option<String>, BrainError> {
        match security_framework::passwords::get_generic_password(SERVICE, account) {
            Ok(value) => String::from_utf8(value)
                .map(Some)
                .map_err(|_| BrainError::SecretStorage("Keychain 凭据不是 UTF-8 文本".into())),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(keychain_error(error)),
        }
    }

    fn set(&self, account: &str, value: &str) -> Result<(), BrainError> {
        security_framework::passwords::set_generic_password(SERVICE, account, value.as_bytes())
            .map_err(keychain_error)
    }

    fn delete(&self, account: &str) -> Result<(), BrainError> {
        match security_framework::passwords::delete_generic_password(SERVICE, account) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
            Err(error) => Err(keychain_error(error)),
        }
    }
}

#[cfg(target_os = "macos")]
const SERVICE: &str = "dev.tether.brains";
#[cfg(target_os = "macos")]
const ITEM_NOT_FOUND: i32 = -25300; // Security.framework 的 errSecItemNotFound

#[cfg(target_os = "macos")]
fn keychain_error(error: security_framework::base::Error) -> BrainError {
    BrainError::SecretStorage(format!("macOS Keychain OSStatus {}", error.code()))
}

#[cfg(not(target_os = "macos"))]
impl SecretStore for MacOsKeychainStore {
    fn get(&self, _: &str) -> Result<Option<String>, BrainError> {
        Err(BrainError::SecretStorage(
            "当前平台没有 macOS Keychain".into(),
        ))
    }

    fn set(&self, _: &str, _: &str) -> Result<(), BrainError> {
        Err(BrainError::SecretStorage(
            "当前平台没有 macOS Keychain".into(),
        ))
    }

    fn delete(&self, _: &str) -> Result<(), BrainError> {
        Err(BrainError::SecretStorage(
            "当前平台没有 macOS Keychain".into(),
        ))
    }
}

/// 供合成测试或临时运行时使用。
#[derive(Default)]
pub struct MemorySecretStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemorySecretStore {
    fn get(&self, account: &str) -> Result<Option<String>, BrainError> {
        Ok(self.0.lock().unwrap().get(account).cloned())
    }

    fn set(&self, account: &str, value: &str) -> Result<(), BrainError> {
        self.0.lock().unwrap().insert(account.into(), value.into());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), BrainError> {
        self.0.lock().unwrap().remove(account);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
