//! Raw platform access is confined here. Network and recovery callers never
//! opt into a macOS authorization dialog.
use super::{KeyAccess, Result, STORE_ERROR};
use std::path::Path;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[cfg(test)]
type TestKeychain = std::sync::Arc<std::sync::Mutex<super::BTreeMap<String, (String, String)>>>;

// A replacement Manager starts a new session against the same system keychain.
#[cfg(test)]
fn test_keychain(root: &Path) -> TestKeychain {
    use std::sync::{Mutex, OnceLock};
    static STORES: OnceLock<Mutex<super::BTreeMap<std::path::PathBuf, TestKeychain>>> =
        OnceLock::new();
    let mut stores = STORES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    stores.retain(|path, entries| std::sync::Arc::strong_count(entries) > 1 || path.exists());
    stores.entry(root.to_owned()).or_default().clone()
}

pub(in crate::routing) struct Vault {
    #[cfg(any(test, target_os = "macos"))]
    store: super::sealed::Store,
    #[cfg(all(not(test), any(target_os = "macos", target_os = "windows")))]
    pub(super) service: &'static str,
    #[cfg(test)]
    pub(in crate::routing) locked: AtomicBool,
    #[cfg(test)]
    pub(in crate::routing) reads: AtomicUsize,
    #[cfg(test)]
    pub(in crate::routing) system_reads: AtomicUsize,
    #[cfg(test)]
    pub(super) prompts: AtomicUsize,
    #[cfg(test)]
    pub(super) requires_permission: std::sync::Mutex<std::collections::BTreeSet<String>>,
    #[cfg(test)]
    pub(super) reject: AtomicBool,
    #[cfg(test)]
    pub(super) entries: TestKeychain,
}

impl Vault {
    pub(in crate::routing) fn new(root: &Path) -> Self {
        #[cfg(not(any(test, target_os = "macos")))]
        let _ = root;
        Self {
            #[cfg(any(test, target_os = "macos"))]
            store: super::sealed::Store::new(root.join("vault-v1.json")),
            #[cfg(all(not(test), any(target_os = "macos", target_os = "windows")))]
            service: "com.aicove.turbo.routing",
            #[cfg(test)]
            locked: AtomicBool::default(),
            #[cfg(test)]
            reads: AtomicUsize::default(),
            #[cfg(test)]
            system_reads: AtomicUsize::default(),
            #[cfg(test)]
            prompts: AtomicUsize::default(),
            #[cfg(test)]
            requires_permission: std::sync::Mutex::default(),
            #[cfg(test)]
            reject: AtomicBool::default(),
            #[cfg(test)]
            entries: test_keychain(root),
        }
    }

    pub(in crate::routing) fn get(&self, id: &str) -> Result<String> {
        self.read(id, KeyAccess::Silent)
    }

    pub(super) fn read(&self, id: &str, access: KeyAccess) -> Result<String> {
        #[cfg(test)]
        if !self.locked.load(Ordering::Acquire) || matches!(access, KeyAccess::Authorized) {
            self.reads.fetch_add(1, Ordering::Relaxed);
        }
        #[cfg(any(test, target_os = "macos"))]
        return self.store.get(self, id, access);
        #[cfg(not(any(test, target_os = "macos")))]
        self.raw_read(id, access)?
            .ok_or_else(|| STORE_ERROR.to_owned())
    }

    pub(in crate::routing) fn set(&self, id: &str, secret: &str) -> Result<()> {
        #[cfg(any(test, target_os = "macos"))]
        return self.store.set(self, id, secret);
        #[cfg(not(any(test, target_os = "macos")))]
        self.raw_set(id, secret)
    }

    pub(in crate::routing) fn remove(&self, id: &str) -> Result<()> {
        #[cfg(any(test, target_os = "macos"))]
        return self.store.remove(self, id);
        #[cfg(not(any(test, target_os = "macos")))]
        self.raw_remove(id)
    }

    pub(super) fn item_stamp(&self, id: &str) -> Option<String> {
        #[cfg(any(test, target_os = "macos"))]
        return self.store.stamp(self, id);
        #[cfg(not(any(test, target_os = "macos")))]
        {
            let _ = id;
            None
        }
    }

    #[cfg(any(test, target_os = "macos"))]
    pub(in crate::routing) fn prepare(
        &self,
        ids: &std::collections::BTreeSet<String>,
        interactive: bool,
    ) -> Result<()> {
        self.store.prepare(self, ids, interactive)
    }

    #[cfg(any(test, target_os = "macos", windows))]
    pub(in crate::routing) fn codex_token(
        &self,
        context: &str,
        previous: Option<&super::SealedToken>,
    ) -> Result<(String, super::SealedToken)> {
        #[cfg(windows)]
        return super::windows_token::codex_token(context, previous);
        #[cfg(not(windows))]
        self.store.codex_token(self, context, previous)
    }

    pub(in crate::routing) fn migration_pending(&self) -> usize {
        #[cfg(any(test, target_os = "macos"))]
        return self
            .store
            .pending
            .load(std::sync::atomic::Ordering::Acquire);
        #[cfg(not(any(test, target_os = "macos")))]
        0
    }

    pub(in crate::routing) fn issue(&self) -> Option<&'static str> {
        #[cfg(any(test, target_os = "macos"))]
        return self.store.issue();
        #[cfg(not(any(test, target_os = "macos")))]
        None
    }

    pub(in crate::routing) fn clear_session(&self) {
        #[cfg(any(test, target_os = "macos"))]
        self.store.clear();
    }
}

#[cfg(test)]
impl Vault {
    pub(super) fn raw_set(&self, id: &str, secret: &str) -> Result<()> {
        if self.locked.load(Ordering::Acquire) {
            return Err(STORE_ERROR.into());
        }
        self.entries
            .lock()
            .map_err(|_| STORE_ERROR)?
            .insert(id.to_owned(), (super::random_id()?, secret.to_owned()));
        Ok(())
    }
    pub(super) fn raw_read(&self, id: &str, access: KeyAccess) -> Result<Option<String>> {
        self.system_reads.fetch_add(1, Ordering::Relaxed);
        if self.locked.load(Ordering::Acquire) {
            return Err(STORE_ERROR.into());
        }
        let entry = self
            .entries
            .lock()
            .map_err(|_| STORE_ERROR)?
            .get(id)
            .map(|(_, s)| s.clone());
        if entry.is_some()
            && self
                .requires_permission
                .lock()
                .map_err(|_| STORE_ERROR)?
                .contains(id)
        {
            if matches!(access, KeyAccess::Silent) {
                return Err(STORE_ERROR.into());
            }
            self.prompts.fetch_add(1, Ordering::Relaxed);
            if self.reject.load(Ordering::Acquire) {
                return Err(STORE_ERROR.into());
            }
        }
        Ok(entry)
    }
    pub(super) fn raw_remove(&self, id: &str) -> Result<()> {
        self.entries.lock().map_err(|_| STORE_ERROR)?.remove(id);
        Ok(())
    }
}

#[cfg(all(not(test), any(target_os = "macos", target_os = "windows")))]
impl Vault {
    fn entry(&self, id: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(self.service, id).map_err(|_| STORE_ERROR.to_owned())
    }
    pub(super) fn raw_set(&self, id: &str, secret: &str) -> Result<()> {
        let entry = self.entry(id)?;
        #[cfg(target_os = "macos")]
        return super::keychain::silently(|| entry.set_password(secret).ok())
            .ok_or_else(|| STORE_ERROR.into());
        #[cfg(target_os = "windows")]
        entry
            .set_password(secret)
            .map_err(|_| STORE_ERROR.to_owned())
    }
    pub(super) fn raw_read(&self, id: &str, access: KeyAccess) -> Result<Option<String>> {
        let entry = self.entry(id)?;
        #[cfg(target_os = "macos")]
        let result = match access {
            KeyAccess::Silent => {
                super::keychain::silently(|| Some(entry.get_password())).ok_or(STORE_ERROR)?
            }
            KeyAccess::Authorized => {
                let _guard = super::keychain::normal_access()?;
                entry.get_password()
            }
        };
        #[cfg(target_os = "windows")]
        let result = {
            let _ = access;
            entry.get_password()
        };
        match result {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(STORE_ERROR.into()),
        }
    }
    pub(super) fn raw_remove(&self, id: &str) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            super::keychain::remove_silently(self.service, id)
        }
        #[cfg(target_os = "windows")]
        match self.entry(id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(STORE_ERROR.into()),
        }
    }
}

#[cfg(all(not(test), not(any(target_os = "macos", target_os = "windows"))))]
impl Vault {
    pub(super) fn raw_set(&self, _: &str, _: &str) -> Result<()> {
        Err(STORE_ERROR.into())
    }
    pub(super) fn raw_read(&self, _: &str, _: KeyAccess) -> Result<Option<String>> {
        Err(STORE_ERROR.into())
    }
    pub(super) fn raw_remove(&self, _: &str) -> Result<()> {
        Err(STORE_ERROR.into())
    }
}
