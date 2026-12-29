//! The macOS vault keeps each secret independently authenticated. Only the
//! migration path can read the Keychain, and only an explicit action may prompt.
mod private_key;
use super::{KeyAccess, Result, STORE_ERROR, Vault, digest, read_json, save_json};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU8, AtomicUsize, Ordering},
    },
};
use zeroize::Zeroizing;

// Keep the original path and account digest so encrypted receipts, backups
// and API keys survive the switch. Version 1 may still need legacy entries.
const LOCAL_VERSION: u8 = 2;
const READY: u8 = 0;
const MIGRATION: u8 = 2;
const INVALID: u8 = 3;
const DAMAGED: &str = "无法验证本机密钥文件。已保留原文件，请检查文件权限或从备份恢复。";
const MIGRATE: &str = "需要授权迁移旧版钥匙串条目。请在 Turbo 的配置页继续。";
const PREFIX: &str = "vault-v1-";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u8,
    account: String,
    items: BTreeMap<String, Record>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(in crate::routing) struct Record {
    nonce: [u8; aead::NONCE_LEN],
    ciphertext: String,
}

struct Master {
    bytes: private_key::Bytes,
}

impl Master {
    fn account(&self) -> String {
        format!("{PREFIX}{}", digest(self.bytes.as_ref()))
    }

    fn cipher(&self) -> Result<aead::LessSafeKey> {
        aead::UnboundKey::new(&aead::AES_256_GCM, self.bytes.as_ref())
            .map(aead::LessSafeKey::new)
            .map_err(|_| DAMAGED.into())
    }

    fn seal(&self, id: &str, value: &str) -> Result<Record> {
        let mut nonce = [0; aead::NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| STORE_ERROR)?;
        let mut data = Zeroizing::new(Vec::with_capacity(
            value.len() + aead::AES_256_GCM.tag_len(),
        ));
        data.extend_from_slice(value.as_bytes());
        self.cipher()?
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(id.as_bytes()),
                &mut *data,
            )
            .map_err(|_| STORE_ERROR)?;
        Ok(Record {
            nonce,
            ciphertext: URL_SAFE_NO_PAD.encode(&*data),
        })
    }

    fn open(&self, id: &str, item: &Record) -> Result<String> {
        let mut data = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(&item.ciphertext)
                .map_err(|_| DAMAGED)?,
        );
        let plain = self
            .cipher()?
            .open_in_place(
                aead::Nonce::assume_unique_for_key(item.nonce),
                aead::Aad::from(id.as_bytes()),
                &mut data,
            )
            .map_err(|_| DAMAGED)?;
        std::str::from_utf8(plain)
            .map(str::to_owned)
            .map_err(|_| DAMAGED.into())
    }
}

pub(super) struct Store {
    path: PathBuf,
    key_path: PathBuf,
    access: Mutex<()>,
    #[cfg(test)]
    pub(super) unavailable: std::sync::atomic::AtomicBool,
    issue: AtomicU8,
    pub(super) pending: AtomicUsize,
}

fn fingerprint(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn legacy_id(id: &str) -> bool {
    fingerprint(id)
        || id.strip_prefix("previous-").is_some_and(|suffix| {
            suffix.len() == 43
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

impl Store {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            key_path: path.with_file_name("private").join("master.key"),
            path,
            access: Mutex::default(),
            #[cfg(test)]
            unavailable: std::sync::atomic::AtomicBool::default(),
            issue: AtomicU8::new(READY),
            pending: AtomicUsize::new(0),
        }
    }

    pub(super) fn issue(&self) -> Option<&'static str> {
        match self.issue.load(Ordering::Acquire) {
            MIGRATION => Some("migration"),
            INVALID => Some("invalid"),
            _ => None,
        }
    }

    fn report(&self, issue: u8, message: &str) -> String {
        self.issue.store(issue, Ordering::Release);
        message.to_owned()
    }

    fn lock(&self) -> Result<MutexGuard<'_, ()>> {
        self.access.lock().map_err(|_| STORE_ERROR.to_owned())
    }

    fn invalid(&self) -> String {
        self.report(INVALID, DAMAGED)
    }

    fn load(&self) -> Result<Option<File>> {
        let file: Option<File> = read_json(&self.path).map_err(|_| self.invalid())?;
        if file.is_none() && self.local_key()?.is_some() {
            // A missing vault must never cause an existing master to be replaced.
            return Err(self.invalid());
        }
        if let Some(f) = &file
            && (!matches!(f.version, 1 | LOCAL_VERSION)
                || !f.account.strip_prefix(PREFIX).is_some_and(fingerprint))
        {
            return Err(self.invalid());
        }
        Ok(file)
    }

    fn local_key(&self) -> Result<Option<Master>> {
        #[cfg(test)]
        if self.unavailable.load(Ordering::Acquire) {
            return Err(self.invalid());
        }
        private_key::read(&self.key_path)
            .map(|bytes| bytes.map(|bytes| Master { bytes }))
            .map_err(|_| self.invalid())
    }

    // Recheck the opened file on every use, including a model-discovery cache hit.
    // No cached key can outlive a permission change, deletion or replacement.
    fn master(&self, file: &File) -> Result<Master> {
        match self.local_key()? {
            Some(key) if key.account() == file.account => Ok(key),
            None if file.version == 1 => Err(self.report(MIGRATION, MIGRATE)),
            _ => Err(self.invalid()),
        }
    }

    fn create(&self, migrating: bool) -> Result<File> {
        let mut key = Master {
            bytes: Zeroizing::new([0; 32]),
        };
        SystemRandom::new()
            .fill(key.bytes.as_mut())
            .map_err(|_| STORE_ERROR)?;
        private_key::install(&self.key_path, &key.bytes).map_err(|_| self.invalid())?;
        let file = File {
            version: if migrating { 1 } else { LOCAL_VERSION },
            account: key.account(),
            items: BTreeMap::new(),
        };
        save_json(&self.path, &file).map_err(|_| self.invalid())?;
        Ok(file)
    }

    fn put(&self, file: &mut File, id: &str, secret: &str) -> Result<()> {
        let key = self.master(file)?;
        file.items.insert(id.to_owned(), key.seal(id, secret)?);
        save_json(&self.path, file)?;
        let written = self.load()?.ok_or(DAMAGED)?;
        if written.account != file.account
            || Zeroizing::new(key.open(id, written.items.get(id).ok_or(DAMAGED)?)?).as_str()
                != secret
        {
            return Err(self.invalid());
        }
        Ok(())
    }

    // Keep the encrypted token with the receipt so a rollback or release also
    // rolls back or releases the token. Never prompt when restoring a client.
    #[cfg(not(windows))]
    pub(super) fn codex_token(
        &self,
        context: &str,
        previous: Option<&Record>,
    ) -> Result<(String, Record)> {
        let _guard = self.lock()?;
        let file = self.load()?.ok_or(STORE_ERROR)?;
        let key = self.master(&file)?;
        if let Some(record) = previous {
            let token = key.open(context, record).map_err(|_| self.invalid())?;
            return Ok((token, record.clone()));
        }
        let token = format!("{}{}", super::LOCAL_PREFIX, super::random_id()?);
        let record = key.seal(context, &token)?;
        Ok((token, record))
    }

    // A legacy master is only copied after checking its identity and decrypting
    // the old records. A crash after the copy is safe: the next launch verifies
    // and reuses the existing private file without another authorization.
    fn migrate_master(&self, vault: &Vault, file: &File, may_prompt: &mut bool) -> Result<()> {
        if file.version != 1 || self.local_key()?.is_some() {
            return Ok(());
        }
        let Some(encoded) = self.legacy_secret(vault, &file.account, may_prompt)? else {
            return Err(self.invalid());
        };
        let decoded = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(encoded.as_bytes())
                .map_err(|_| self.invalid())?,
        );
        let key = Master {
            bytes: Zeroizing::new(decoded.as_slice().try_into().map_err(|_| self.invalid())?),
        };
        if key.account() != file.account {
            return Err(self.invalid());
        }
        for (id, record) in &file.items {
            let _verified = Zeroizing::new(key.open(id, record).map_err(|_| self.invalid())?);
        }
        private_key::install(&self.key_path, &key.bytes).map_err(|_| self.invalid())
    }

    fn legacy_secret(
        &self,
        vault: &Vault,
        id: &str,
        may_prompt: &mut bool,
    ) -> Result<Option<Zeroizing<String>>> {
        let value = match vault.raw_read(id, KeyAccess::Silent) {
            Ok(value) => value,
            Err(_) if *may_prompt => {
                *may_prompt = false;
                vault
                    .raw_read(id, KeyAccess::Authorized)
                    .map_err(|_| self.report(MIGRATION, MIGRATE))?
            }
            Err(_) => return Err(self.report(MIGRATION, MIGRATE)),
        };
        Ok(value.map(Zeroizing::new))
    }

    pub(super) fn prepare(
        &self,
        vault: &Vault,
        ids: &BTreeSet<String>,
        interactive: bool,
    ) -> Result<()> {
        let _guard = self.lock()?;
        let mut file = self.load()?;
        let mut may_prompt = interactive;
        if let Some(existing) = &file {
            self.migrate_master(vault, existing, &mut may_prompt)?;
            let key = self.master(existing)?;
            for (id, record) in &existing.items {
                if ids.contains(id) {
                    let _verified =
                        Zeroizing::new(key.open(id, record).map_err(|_| self.invalid())?);
                }
            }
        }

        // A completed local vault never probes Keychain, even for a missing ID.
        if file.as_ref().is_none_or(|f| f.version != LOCAL_VERSION) {
            let mut pending = 0;
            for id in ids {
                if !legacy_id(id) || file.as_ref().is_some_and(|f| f.items.contains_key(id)) {
                    continue;
                }
                let allowed = may_prompt;
                let value = match self.legacy_secret(vault, id, &mut may_prompt) {
                    Ok(Some(value)) => value,
                    Ok(None) => continue,
                    Err(_) if !allowed => {
                        pending += 1;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if file.is_none() {
                    file = Some(self.create(true)?);
                }
                self.put(file.as_mut().ok_or(STORE_ERROR)?, id, &value)?;
                let _ = vault.raw_remove(id);
            }
            self.pending.store(pending, Ordering::Release);
            if pending > 0 {
                self.issue.store(MIGRATION, Ordering::Release);
                return if interactive {
                    Ok(())
                } else {
                    Err(MIGRATE.into())
                };
            }
            if let Some(mut completed) = file {
                completed.version = LOCAL_VERSION;
                save_json(&self.path, &completed).map_err(|_| self.invalid())?;
            }
        }
        self.pending.store(0, Ordering::Release);
        self.issue.store(READY, Ordering::Release);
        Ok(())
    }

    pub(super) fn get(&self, id: &str) -> Result<String> {
        let _guard = self.lock()?;
        let file = self.load()?.ok_or(STORE_ERROR)?;
        let item = file.items.get(id).ok_or(STORE_ERROR)?;
        self.master(&file)?
            .open(id, item)
            .map_err(|_| self.invalid())
    }

    pub(super) fn set(&self, id: &str, value: &str) -> Result<()> {
        let _guard = self.lock()?;
        // An explicit save must not finalize a new vault while older entries
        // are still waiting for the user's permission.
        if self.issue() == Some("migration") {
            return Err(MIGRATE.into());
        }
        let mut file = match self.load()? {
            Some(file) if file.version == LOCAL_VERSION => file,
            Some(_) => return Err(self.report(MIGRATION, MIGRATE)),
            None => self.create(false)?,
        };
        self.put(&mut file, id, value)
    }

    pub(super) fn remove(&self, id: &str) -> Result<()> {
        let _guard = self.lock()?;
        let Some(mut file) = self.load()? else {
            return Ok(());
        };
        if file.items.remove(id).is_some() {
            self.master(&file)?;
            save_json(&self.path, &file)?;
        }
        Ok(())
    }

    pub(super) fn stamp(&self, id: &str) -> Option<String> {
        let _guard = self.lock().ok()?;
        let file = self.load().ok()??;
        let item = file.items.get(id)?;
        self.master(&file).ok()?;
        Some(format!(
            "{}|{}|{}",
            file.account,
            URL_SAFE_NO_PAD.encode(item.nonce),
            digest(item.ciphertext.as_bytes())
        ))
    }
}

#[cfg(test)]
mod tests;
