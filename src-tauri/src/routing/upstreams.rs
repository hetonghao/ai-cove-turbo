use super::{Result, digest, read_json, save_json};
use axum::http::{HeaderMap, HeaderValue, header};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

pub(crate) const PRESET: &str = "ai-cove";
pub(crate) const LOCAL_PREFIX: &str = "turbo_local_";
const STORE_ERROR: &str = "系统凭据库不可用，已停止该绑定。请解锁后重试";

pub(super) fn random_id() -> Result<String> {
    let mut bytes = [0_u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "无法生成安全的本机凭据")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub(super) struct Vault {
    #[cfg(all(not(test), any(target_os = "macos", target_os = "windows")))]
    service: &'static str,
    #[cfg(test)]
    pub(super) locked: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    entries: std::sync::Mutex<BTreeMap<String, String>>,
}

impl Default for Vault {
    fn default() -> Self {
        Self {
            #[cfg(all(not(test), any(target_os = "macos", target_os = "windows")))]
            service: "com.aicove.turbo.routing",
            #[cfg(test)]
            locked: Default::default(),
            #[cfg(test)]
            entries: Default::default(),
        }
    }
}

#[cfg(test)]
impl Vault {
    pub(crate) fn set(&self, id: &str, secret: &str) -> Result<()> {
        self.entries
            .lock()
            .map_err(|_| STORE_ERROR)?
            .insert(id.to_owned(), secret.to_owned());
        Ok(())
    }
    pub(crate) fn get(&self, id: &str) -> Result<String> {
        if self.locked.load(std::sync::atomic::Ordering::Acquire) {
            return Err(STORE_ERROR.into());
        }
        self.entries
            .lock()
            .map_err(|_| STORE_ERROR)?
            .get(id)
            .cloned()
            .ok_or_else(|| STORE_ERROR.into())
    }
    pub(crate) fn remove(&self, id: &str) -> Result<()> {
        self.entries.lock().map_err(|_| STORE_ERROR)?.remove(id);
        Ok(())
    }
}

#[cfg(all(not(test), any(target_os = "macos", target_os = "windows")))]
impl Vault {
    fn entry(&self, id: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(self.service, id).map_err(|_| STORE_ERROR.to_owned())
    }
    pub(crate) fn set(&self, id: &str, secret: &str) -> Result<()> {
        self.entry(id)?
            .set_password(secret)
            .map_err(|_| STORE_ERROR.to_owned())
    }
    pub(crate) fn get(&self, id: &str) -> Result<String> {
        self.entry(id)?
            .get_password()
            .map_err(|_| STORE_ERROR.to_owned())
    }
    pub(crate) fn remove(&self, id: &str) -> Result<()> {
        match self.entry(id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(STORE_ERROR.into()),
        }
    }
}
#[cfg(all(not(test), not(any(target_os = "macos", target_os = "windows"))))]
impl Vault {
    pub(crate) fn set(&self, _: &str, _: &str) -> Result<()> {
        Err(STORE_ERROR.into())
    }
    pub(crate) fn get(&self, _: &str) -> Result<String> {
        Err(STORE_ERROR.into())
    }
    pub(crate) fn remove(&self, _: &str) -> Result<()> {
        Err(STORE_ERROR.into())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Auth {
    Bearer,
    Anthropic,
    Google,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NewUpstream {
    pub id: Option<String>,
    pub name: String,
    pub base_url: String,
    pub auth: Auth,
    pub api_key: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Upstream {
    pub id: String,
    pub name: String,
    pub root: String,
    pub auth: Auth,
    pub credential_version: Option<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

impl Upstream {
    fn credential_id(&self) -> Result<String> {
        let version = self
            .credential_version
            .as_deref()
            .ok_or("请先在上游设置中保存 API 密钥")?;
        Ok(digest(
            format!("{}\0{}\0{:?}\0{version}", self.id, self.root, self.auth).as_bytes(),
        ))
    }
    pub(super) fn headers(&self, vault: &Vault) -> Result<HeaderMap> {
        let key = vault.get(&self.credential_id()?)?;
        let (header_name, value) = match self.auth {
            Auth::Bearer => (header::AUTHORIZATION, format!("Bearer {key}")),
            Auth::Anthropic => (header::HeaderName::from_static("x-api-key"), key),
            Auth::Google => (header::HeaderName::from_static("x-goog-api-key"), key),
        };
        let mut headers = HeaderMap::new();
        let mut value = HeaderValue::from_str(&value).map_err(|_| "认证值无效")?;
        value.set_sensitive(true);
        headers.insert(header_name, value);
        Ok(headers)
    }
    pub(crate) fn is_preset(&self) -> bool {
        #[cfg(test)]
        if self.id == PRESET
            && self.root.starts_with("http://127.0.0.1:")
            && self.extra.get("loopbackFixture") == Some(&Value::Bool(true))
        {
            return true;
        }
        self.id == PRESET && self.root == "https://api.ai-cove.com"
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Upstreams {
    schema_version: u32,
    pub items: Vec<Upstream>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

pub(super) fn normalize_root(raw: &str) -> Result<String> {
    let invalid = "请填写不含密钥、参数和操作路径的 HTTPS 上游基址";
    let url = crate::config::validate_upstream_override(raw).map_err(|_| invalid)?;
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    if url.scheme() != "https"
        || url.query().is_some()
        || url.fragment().is_some()
        || host == "localhost"
        || host.ends_with(".localhost")
        || raw.contains(['%', '\\'])
        || raw.split('/').any(|s| matches!(s, "." | ".."))
        || host.contains("::ffff:")
    {
        return Err(invalid.into());
    }
    let value = url.as_str().trim_end_matches('/');
    if [
        "/responses",
        "/chat/completions",
        "/messages",
        "/models",
        "/responses/compact",
        ":generateContent",
        ":streamGenerateContent",
    ]
    .iter()
    .any(|p| value.ends_with(p))
    {
        return Err(invalid.into());
    }
    Ok(value
        .strip_suffix("/v1beta")
        .or_else(|| value.strip_suffix("/v1"))
        .unwrap_or(value)
        .to_owned())
}

impl Upstreams {
    pub(super) const fn empty() -> Self {
        Self {
            schema_version: 1,
            items: Vec::new(),
            extra: BTreeMap::new(),
        }
    }
    pub(crate) fn open(path: &Path) -> Result<Self> {
        if let Some(sources) = read_json::<Self>(path)? {
            if sources.schema_version != 1 {
                return Err("上游设置需要更新版本的 Turbo".into());
            }
            let mut seen = std::collections::HashSet::new();
            for source in &sources.items {
                if !seen.insert(&source.id)
                    || source.id.is_empty()
                    || normalize_root(&source.root)? != source.root
                    || (source.id == PRESET && !source.is_preset())
                {
                    return Err("上游地址已变化，需重新授权".into());
                }
            }
            return Ok(sources);
        }
        Ok(Self {
            schema_version: 1,
            items: vec![Upstream {
                id: PRESET.into(),
                name: "AI Cove".into(),
                root: normalize_root(crate::config::AI_COVE_UPSTREAM)?,
                auth: Auth::Bearer,
                credential_version: None,
                extra: BTreeMap::new(),
            }],
            extra: BTreeMap::new(),
        })
    }
    pub(super) fn check_current(&self, path: &Path) -> Result<()> {
        let current = match read_json::<Self>(path)? {
            Some(current) => current,
            None => Self::open(path)?,
        };
        if *self != current {
            return Err("上游设置已在外部更改，请先重新检测".into());
        }
        Ok(())
    }
    pub(super) fn remove(&mut self, path: &Path, vault: &Vault, id: &str) -> Result<()> {
        if self.get(id)?.is_preset() {
            return Err("AI Cove 是内置上游，可单独撤销密钥".into());
        }
        self.revoke(path, vault, id)?;
        let mut next = self.clone();
        next.items.retain(|source| source.id != id);
        save_json(path, &next)?;
        *self = next;
        Ok(())
    }
    pub(crate) fn get(&self, id: &str) -> Result<&Upstream> {
        self.items
            .iter()
            .find(|u| u.id == id)
            .ok_or_else(|| "未找到该上游，请重新选择".into())
    }
    pub(crate) fn save(
        &mut self,
        path: &Path,
        vault: &Vault,
        input: NewUpstream,
    ) -> Result<String> {
        self.check_current(path)?;
        let root = normalize_root(&input.base_url)?;
        let key = input.api_key.trim();
        if key.is_empty()
            || key.starts_with(LOCAL_PREFIX)
            || !key.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err("请输入有效的上游 API 密钥".into());
        }
        let name = input.name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err("请填写上游名称".into());
        }
        let mut next = self.clone();
        let id = match input.id {
            Some(id) => {
                let old = self.get(&id)?;
                if old.root != root || old.auth != input.auth {
                    return Err("更改地址或认证类型时请新建上游".into());
                }
                id
            }
            None => random_id()?,
        };
        let mut source = Upstream {
            id: id.clone(),
            name: name.to_owned(),
            root,
            auth: input.auth,
            credential_version: Some(random_id()?),
            extra: BTreeMap::new(),
        };
        let old_ref = self.get(&id).ok().and_then(|old| old.credential_id().ok());
        let new_ref = source.credential_id()?;
        if let Some(current) = next.items.iter_mut().find(|u| u.id == id) {
            source.extra.clone_from(&current.extra);
            *current = source;
        } else {
            next.items.push(source);
        }
        vault.set(&new_ref, key)?;
        if let Err(err) = save_json(path, &next) {
            let _ = vault.remove(&new_ref);
            return Err(err);
        }
        *self = next;
        if let Some(old) = old_ref {
            let _ = vault.remove(&old);
        }
        Ok(id)
    }
    pub(crate) fn revoke(&mut self, path: &Path, vault: &Vault, id: &str) -> Result<()> {
        self.check_current(path)?;
        let mut next = self.clone();
        let source = next
            .items
            .iter_mut()
            .find(|u| u.id == id)
            .ok_or("未找到上游")?;
        if let Ok(key) = source.credential_id() {
            vault.remove(&key)?;
        }
        source.credential_version = None;
        save_json(path, &next)?;
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binding_credentials_are_scoped_and_revocable() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = dir.path().join("upstreams.json");
        let vault = Vault::default();
        let mut items = Upstreams::open(&path)?;
        let id = items.save(
            &path,
            &vault,
            NewUpstream {
                id: None,
                name: "one".into(),
                base_url: "https://example.org/gateway/v1/".into(),
                auth: Auth::Bearer,
                api_key: "test-only".into(),
            },
        )?;
        let item = items.get(&id)?;
        assert_eq!(item.root, "https://example.org/gateway");
        assert_eq!(item.headers(&vault)?["authorization"], "Bearer test-only");
        assert!(
            !std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())?
                .contains("test-only")
        );
        let mut cloned = item.clone();
        cloned.root = "https://different.example".into();
        assert!(cloned.headers(&vault).is_err());
        items.revoke(&path, &vault, &id)?;
        assert!(items.get(&id)?.headers(&vault).is_err());
        Ok(())
    }
}

#[cfg(test)]
impl Upstreams {
    pub(super) fn point_to_fixture(
        &mut self,
        id: &str,
        addr: std::net::SocketAddr,
        vault: &Vault,
        private: bool,
    ) -> Result<()> {
        assert!(addr.ip().is_loopback());
        let source = self
            .items
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or("no source")?;
        let old = vault.get(&source.credential_id()?)?;
        if private {
            source.root = format!("http://{addr}");
            source
                .extra
                .insert("loopbackFixture".into(), Value::Bool(true));
        } else {
            source.root = format!("http://{addr}/gateway");
        }
        vault.set(&source.credential_id()?, &old)
    }
}
