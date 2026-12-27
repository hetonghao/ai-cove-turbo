use super::{Result, adapters::Agent, digest, read_json, save_json};
use axum::http::{HeaderMap, HeaderValue, header};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

mod discovery_keys;
pub(super) use discovery_keys::{DiscoveryKeys, KeyAccess};
#[cfg(target_os = "macos")]
mod keychain;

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
    pub(super) reads: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    entries: std::sync::Mutex<BTreeMap<String, (String, String)>>,
}

impl Default for Vault {
    fn default() -> Self {
        Self {
            #[cfg(all(not(test), any(target_os = "macos", target_os = "windows")))]
            service: "com.aicove.turbo.routing",
            #[cfg(test)]
            locked: Default::default(),
            #[cfg(test)]
            reads: std::sync::atomic::AtomicUsize::new(0),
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
            .insert(id.to_owned(), (random_id()?, secret.to_owned()));
        Ok(())
    }
    pub(crate) fn get(&self, id: &str) -> Result<String> {
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.locked.load(std::sync::atomic::Ordering::Acquire) {
            return Err(STORE_ERROR.into());
        }
        self.entries
            .lock()
            .map_err(|_| STORE_ERROR)?
            .get(id)
            .map(|(_, secret)| secret.clone())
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
        #[cfg(target_os = "macos")]
        let _access = keychain::normal_access()?;
        self.entry(id)?
            .set_password(secret)
            .map_err(|_| STORE_ERROR.to_owned())
    }
    pub(crate) fn get(&self, id: &str) -> Result<String> {
        #[cfg(target_os = "macos")]
        let _access = keychain::normal_access()?;
        self.entry(id)?
            .get_password()
            .map_err(|_| STORE_ERROR.to_owned())
    }
    pub(crate) fn remove(&self, id: &str) -> Result<()> {
        #[cfg(target_os = "macos")]
        let _access = keychain::normal_access()?;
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
#[cfg(test)]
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
    #[serde(skip)]
    pub owner: Option<Agent>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

impl Upstream {
    pub(super) fn scope(&self) -> String {
        self.owner.map_or_else(
            || self.id.clone(),
            |agent| format!("{}@{}", self.id, agent.id()),
        )
    }
    fn credential_id(&self) -> Result<String> {
        let version = self
            .credential_version
            .as_deref()
            .ok_or("请先设置 AI Cove 全局密钥或智能体专属密钥")?;
        Ok(digest(
            format!(
                "{}\0{}\0{:?}\0{version}",
                self.scope(),
                self.root,
                self.auth
            )
            .as_bytes(),
        ))
    }
    pub(super) fn secret(&self, vault: &Vault) -> Result<String> {
        vault.get(&self.credential_id()?)
    }
    pub(super) fn headers(&self, vault: &Vault) -> Result<HeaderMap> {
        self.headers_for_key(self.secret(vault)?)
    }
    pub(super) fn headers_for_key(&self, key: String) -> Result<HeaderMap> {
        if super::is_proxy_token(&key) {
            return Err("本机代理令牌无法用作 AI Cove 密钥".into());
        }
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
    #[serde(default)]
    pub agent_keys: BTreeMap<Agent, String>,
    #[serde(default)]
    pub key_choices: std::collections::BTreeSet<Agent>,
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
            agent_keys: BTreeMap::new(),
            key_choices: std::collections::BTreeSet::new(),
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
                    || (source.id == PRESET && (!source.is_preset() || source.auth != Auth::Bearer))
                {
                    return Err("上游地址已变化，需重新授权".into());
                }
            }
            sources.get(PRESET)?;
            return Ok(sources);
        }
        Ok(Self {
            schema_version: 1,
            agent_keys: BTreeMap::new(),
            key_choices: std::collections::BTreeSet::new(),
            items: vec![Upstream {
                owner: None,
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
    pub(super) fn effective(&self, id: &str, agent: Option<Agent>) -> Result<Upstream> {
        let mut source = self.get(id)?.clone();
        if id == PRESET
            && let Some(app) = agent
            && let Some(version) = self.agent_keys.get(&app)
        {
            source.credential_version = Some(version.clone());
            source.owner = Some(app);
        }
        Ok(source)
    }

    pub(super) fn set_key(
        &mut self,
        path: &Path,
        vault: &Vault,
        agent: Option<Agent>,
        key: Option<&str>,
        user_choice: bool,
    ) -> Result<()> {
        self.check_current(path)?;
        let key = key.map(str::trim);
        if let Some(value) = key
            && (value.is_empty()
                || value.len() > 2048
                || super::is_proxy_token(value)
                || !value.bytes().all(|c| c.is_ascii_graphic()))
        {
            return Err("请输入有效的 AI Cove API 密钥".into());
        }
        let previous = self.effective(PRESET, agent)?;
        let mut next = self.clone();
        let version = key.map(|_| random_id()).transpose()?;
        if let Some(app) = agent {
            if user_choice {
                next.key_choices.insert(app);
            }
            if let Some(v) = version {
                next.agent_keys.insert(app, v);
            } else {
                next.agent_keys.remove(&app);
            }
        } else {
            next.items
                .iter_mut()
                .find(|item| item.id == PRESET)
                .ok_or("缺少 AI Cove 设置")?
                .credential_version = version;
        }
        let replacement = next.effective(PRESET, agent)?;
        let new_ref = key.map(|_| replacement.credential_id()).transpose()?;
        if let (Some(id), Some(value)) = (&new_ref, key) {
            vault.set(id, value)?;
        }
        if let Err(error) = save_json(path, &next) {
            if let Some(id) = new_ref {
                let _ = vault.remove(&id);
            }
            return Err(error);
        }
        *self = next;
        if previous.owner == agent
            && let Ok(id) = previous.credential_id()
        {
            // keyring's macOS delete reads the old password first. Replacing
            // a key must not ask for permission to read the superseded value.
            #[cfg(all(not(test), target_os = "macos"))]
            if key.is_some() {
                keychain::remove_replaced(vault.service, &id);
                return Ok(());
            }
            let _ = vault.remove(&id);
        }
        Ok(())
    }
    #[cfg(test)]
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
    #[cfg(test)]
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
            owner: None,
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
    #[cfg(test)]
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
    fn preset_routes_with_either_trailing_slash_match_the_startup_probe() -> Result<()> {
        let startup = crate::config::AI_COVE_UPSTREAM;
        for address in [startup.to_owned(), format!("{startup}/")] {
            let root = normalize_root(&address)?;
            assert_eq!(root, "https://api.ai-cove.com");
            assert_eq!(format!("{root}/v1"), startup);
        }
        Ok(())
    }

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
