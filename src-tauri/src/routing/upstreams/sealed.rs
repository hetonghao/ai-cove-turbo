//! One macOS keychain entry protects independently authenticated credentials.
//! The session mutex serializes first use, migration and atomic file updates.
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

const READY: u8 = 0;
const LOCKED: u8 = 1;
const MIGRATION: u8 = 2;
const INVALID: u8 = 3;
const DAMAGED: &str = "无法验证本机密钥文件或钥匙串主密钥。已保留原文件，请检查备份。";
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
    account: String,
    stamp: String,
    bytes: Zeroizing<Vec<u8>>,
}

impl Master {
    fn cipher(&self) -> Result<aead::LessSafeKey> {
        aead::UnboundKey::new(&aead::AES_256_GCM, &self.bytes)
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

#[derive(Default)]
struct Session {
    master: Option<Master>,
    startup_attempted: bool,
}

impl Session {
    fn check_access(&mut self, vault: &Vault, account: &str) {
        if self.master.as_ref().is_some_and(|key| {
            key.account != account || vault.system_stamp(account).as_ref() != Some(&key.stamp)
        }) {
            self.master = None;
        }
    }
}

pub(super) struct Store {
    path: PathBuf,
    session: Mutex<Session>,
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
            path,
            session: Mutex::default(),
            issue: AtomicU8::new(READY),
            pending: AtomicUsize::new(0),
        }
    }

    pub(super) fn issue(&self) -> Option<&'static str> {
        match self.issue.load(Ordering::Acquire) {
            MIGRATION => Some("migration"),
            LOCKED => Some("locked"),
            INVALID => Some("invalid"),
            _ => None,
        }
    }

    fn report(&self, issue: u8, message: &str) -> String {
        self.issue.store(issue, Ordering::Release);
        message.to_owned()
    }

    fn lock(&self) -> Result<MutexGuard<'_, Session>> {
        self.session.lock().map_err(|_| STORE_ERROR.to_owned())
    }

    pub(super) fn clear(&self) {
        self.session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .master = None;
    }

    fn load(&self) -> Result<Option<File>> {
        let file: Option<File> =
            read_json(&self.path).map_err(|_| self.report(INVALID, DAMAGED))?;
        if let Some(f) = &file
            && (f.version != 1 || !f.account.strip_prefix(PREFIX).is_some_and(fingerprint))
        {
            return Err(self.report(INVALID, DAMAGED));
        }
        Ok(file)
    }

    fn unlock<'a>(
        &self,
        vault: &Vault,
        session: &'a mut Session,
        account: &str,
        access: KeyAccess,
    ) -> Result<&'a Master> {
        session.check_access(vault, account);
        if session.master.is_none() {
            let value = Zeroizing::new(
                vault
                    .raw_read(account, access)
                    .map_err(|_| self.report(LOCKED, STORE_ERROR))?
                    .ok_or_else(|| self.report(INVALID, DAMAGED))?,
            );
            let bytes = Zeroizing::new(
                URL_SAFE_NO_PAD
                    .decode(value.as_bytes())
                    .map_err(|_| self.report(INVALID, DAMAGED))?,
            );
            if bytes.len() != 32 || format!("{PREFIX}{}", digest(&bytes)) != account {
                return Err(self.report(INVALID, DAMAGED));
            }
            let stamp = vault
                .system_stamp(account)
                .ok_or_else(|| self.report(LOCKED, STORE_ERROR))?;
            session.master = Some(Master {
                account: account.to_owned(),
                stamp,
                bytes,
            });
        }
        session.master.as_ref().ok_or_else(|| STORE_ERROR.into())
    }

    fn create(&self, vault: &Vault) -> Result<File> {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        SystemRandom::new()
            .fill(&mut *bytes)
            .map_err(|_| STORE_ERROR)?;
        let account = format!("{PREFIX}{}", digest(&*bytes));
        let value = Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes.as_slice()));
        vault
            .raw_set(&account, &value)
            .map_err(|_| self.report(LOCKED, STORE_ERROR))?;
        let file = File {
            version: 1,
            account,
            items: BTreeMap::new(),
        };
        if let Err(error) = save_json(&self.path, &file) {
            let _ = vault.raw_remove(&file.account);
            return Err(error);
        }
        Ok(file)
    }

    fn put(
        &self,
        vault: &Vault,
        session: &mut Session,
        file: &mut File,
        id: &str,
        secret: &str,
    ) -> Result<()> {
        let key = self.unlock(vault, session, &file.account, KeyAccess::Silent)?;
        file.items.insert(id.to_owned(), key.seal(id, secret)?);
        save_json(&self.path, file)?;
        let written = self.load()?.ok_or(DAMAGED)?;
        if written.account != key.account
            || Zeroizing::new(key.open(id, written.items.get(id).ok_or(DAMAGED)?)?).as_str()
                != secret
        {
            return Err(self.report(INVALID, DAMAGED));
        }
        Ok(())
    }

    // Keep the encrypted token with the receipt so a rollback or release also
    // rolls back or releases the token. Never prompt when restoring a client.
    #[cfg(not(windows))]
    pub(super) fn codex_token(
        &self,
        vault: &Vault,
        context: &str,
        previous: Option<&Record>,
    ) -> Result<(String, Record)> {
        let mut session = self.lock()?;
        let file = self.load()?.ok_or(STORE_ERROR)?;
        let key = self.unlock(vault, &mut session, &file.account, KeyAccess::Silent)?;
        let pair = if let Some(record) = previous {
            let token = key
                .open(context, record)
                .map_err(|_| self.report(INVALID, DAMAGED))?;
            (token, record.clone())
        } else {
            let token = format!("{}{}", super::LOCAL_PREFIX, super::random_id()?);
            let record = key.seal(context, &token)?;
            (token, record)
        };
        drop(session);
        Ok(pair)
    }

    pub(super) fn prepare(
        &self,
        vault: &Vault,
        ids: &BTreeSet<String>,
        interactive: bool,
    ) -> Result<()> {
        let mut session = self.lock()?;
        let mut file = self.load()?;
        let access = if interactive || !session.startup_attempted {
            KeyAccess::Authorized
        } else {
            KeyAccess::Silent
        };
        session.startup_attempted = true;
        let mut may_prompt = interactive;
        if let Some(existing) = &file {
            // An unlock and a legacy ACL prompt must never share one click.
            let access = if session.master.is_some() {
                KeyAccess::Silent
            } else {
                may_prompt = false;
                access
            };
            let key = self.unlock(vault, &mut session, &existing.account, access)?;
            for (id, record) in &existing.items {
                if ids.contains(id) {
                    let _verified = Zeroizing::new(
                        key.open(id, record)
                            .map_err(|_| self.report(INVALID, DAMAGED))?,
                    );
                }
            }
        }
        let mut pending = 0;
        for id in ids {
            if !legacy_id(id) || file.as_ref().is_some_and(|f| f.items.contains_key(id)) {
                continue;
            }
            // Old items have independent ACLs. Only an explicit migration may prompt.
            let legacy = match vault.raw_read(id, KeyAccess::Silent) {
                Ok(value) => value,
                Err(_) if may_prompt => {
                    may_prompt = false;
                    vault
                        .raw_read(id, KeyAccess::Authorized)
                        .map_err(|_| self.report(MIGRATION, MIGRATE))?
                }
                Err(_) => {
                    pending += 1;
                    continue;
                }
            };
            let Some(value) = legacy.map(Zeroizing::new) else {
                continue;
            };
            if file.is_none() {
                file = Some(self.create(vault)?);
            }
            self.put(
                vault,
                &mut session,
                file.as_mut().ok_or(STORE_ERROR)?,
                id,
                &value,
            )?;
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
        self.issue.store(READY, Ordering::Release);
        drop(session);
        Ok(())
    }

    pub(super) fn get(&self, vault: &Vault, id: &str, access: KeyAccess) -> Result<String> {
        let mut session = self.lock()?;
        let file = self.load()?.ok_or(STORE_ERROR)?;
        let item = file.items.get(id).ok_or(STORE_ERROR)?;
        let key = self.unlock(vault, &mut session, &file.account, access)?;
        let result = key
            .open(id, item)
            .map_err(|_| self.report(INVALID, DAMAGED));
        drop(session);
        result
    }

    pub(super) fn set(&self, vault: &Vault, id: &str, value: &str) -> Result<()> {
        let mut session = self.lock()?;
        let mut file = match self.load()? {
            Some(file) => file,
            None => self.create(vault)?,
        };
        self.put(vault, &mut session, &mut file, id, value)
    }

    pub(super) fn remove(&self, vault: &Vault, id: &str) -> Result<()> {
        let mut session = self.lock()?;
        let Some(mut file) = self.load()? else {
            return Ok(());
        };
        if file.items.remove(id).is_some() {
            self.unlock(vault, &mut session, &file.account, KeyAccess::Silent)?;
            save_json(&self.path, &file)?;
        }
        Ok(())
    }

    pub(super) fn stamp(&self, vault: &Vault, id: &str) -> Option<String> {
        let mut session = self.lock().ok()?;
        let file = self.load().ok()??;
        let item = file.items.get(id)?;
        session.check_access(vault, &file.account);
        let key = session.master.as_ref()?;
        let value = format!(
            "{}|{}|{}|{}",
            key.account,
            key.stamp,
            URL_SAFE_NO_PAD.encode(item.nonce),
            digest(item.ciphertext.as_bytes())
        );
        drop(session);
        Some(value)
    }
}

#[cfg(test)]
mod tests;
