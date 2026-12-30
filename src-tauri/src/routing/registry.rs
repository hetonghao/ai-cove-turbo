//! Immutable route snapshots shared with the proxy. Replacing a binding retires
//! its token immediately. In-flight calls keep their original upstream and options.
use super::{
    ApiFormat,
    adapters::{Agent, Selection},
    digest,
    upstreams::{LOCAL_PREFIX, PRESET, Upstream, Upstreams, Vault},
};
use axum::http::HeaderMap;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) struct Binding {
    pub target_id: String,
    pub agent: Agent,
    pub version: String,
    pub source: Upstream,
    pub websockets: bool,
    pub native: bool,
    // The models endpoint must return the same order as the applied selection.
    pub models: Vec<(String, ApiFormat)>,
    pub genai_models: Vec<serde_json::Value>,
    vault: Arc<Vault>,
    credential_digest: String,
    active: AtomicBool,
    token_digest: Option<String>,
    responses: RwLock<VecDeque<(String, String)>>,
}
impl std::fmt::Debug for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Binding")
            .field("agent", &self.agent)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}
impl Binding {
    pub(super) fn new(
        selection: &Selection,
        version: String,
        source: Upstream,
        vault: Arc<Vault>,
        auth: &HeaderMap,
        token: &str,
    ) -> Self {
        Self {
            target_id: selection.id(),
            agent: selection.agent,
            websockets: selection.websockets,
            native: selection.native,
            version,
            source,
            genai_models: selection.genai_model_list(),
            models: selection
                .models
                .iter()
                .filter_map(|m| Some((m.raw_model_id.clone(), m.api_format?)))
                .collect(),
            vault,
            credential_digest: Self::authentication_digest(auth),
            token_digest: (!selection.native || !token.is_empty())
                .then(|| digest(token.as_bytes())),
            responses: RwLock::default(),
            active: AtomicBool::new(true),
        }
    }

    fn authentication_digest(auth: &HeaderMap) -> String {
        auth.values()
            .next()
            .map_or_else(String::new, |value| digest(value.as_bytes()))
    }
    pub(super) fn matches_auth(&self, headers: &HeaderMap) -> bool {
        Self::authentication_digest(headers) == self.credential_digest
    }
    pub(crate) async fn authorize(self: &Arc<Self>) -> Result<HeaderMap, ()> {
        if !self.active.load(Ordering::Acquire) {
            return Err(());
        }
        let binding = Arc::clone(self);
        let result =
            tokio::task::spawn_blocking(move || binding.source.headers(&binding.vault)).await;
        if let Ok(Ok(headers)) = result
            && self.matches_auth(&headers)
            && self.active.load(Ordering::Acquire)
        {
            return Ok(headers);
        }
        self.active.store(false, Ordering::Release);
        Err(())
    }
    pub(crate) fn accepts(&self, token: &str) -> bool {
        self.active.load(Ordering::Acquire)
            && self.token_digest.as_ref().map_or_else(
                || !token.contains(LOCAL_PREFIX),
                |expected| token.starts_with(LOCAL_PREFIX) && digest(token.as_bytes()) == *expected,
            )
    }
    #[cfg(test)]
    pub(crate) const fn requires_token(&self) -> bool {
        self.token_digest.is_some()
    }
    pub(crate) fn allows(&self, model: &str, api: ApiFormat) -> bool {
        self.active.load(Ordering::Acquire)
            && (if self.native {
                api.native_value(self.agent).is_some() && api.accepts_model(model)
            } else {
                self.models
                    .iter()
                    .any(|(id, format)| id == model && *format == api)
            })
    }
    // A new binding starts with an empty continuation history. Keep only identifiers
    // for successful turns, with bounded memory and no response text on disk.
    pub(crate) fn completed(&self, model: &str, response: &str) {
        if !self.allows(model, ApiFormat::OpenAiResponses)
            || response.is_empty()
            || response.len() > 512
        {
            return;
        }
        if let Ok(mut recent) = self.responses.write() {
            if recent.len() >= 256 {
                recent.pop_front();
            }
            recent.push_back((digest(response.as_bytes()), model.to_owned()));
        }
    }
    pub(crate) fn can_resume(&self, model: &str, previous: &str) -> bool {
        let key = digest(previous.as_bytes());
        self.responses.read().is_ok_and(|recent| {
            recent
                .iter()
                .rev()
                .find(|(id, _)| id == &key)
                .is_some_and(|(_, name)| name == model)
        })
    }
}
// The listener is started before client configuration is applied. Share key
// references with it, never a copy of a password or the configuration manager.
struct SavedKey {
    source: Upstream,
    denied: bool,
}

#[cfg_attr(test, derive(Default))]
pub(crate) struct Registry {
    transitioning: AtomicBool,
    bindings: RwLock<BTreeMap<String, Arc<Binding>>>,
    keys: RwLock<BTreeMap<Option<Agent>, SavedKey>>,
    vault: Option<Arc<Vault>>,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry").finish_non_exhaustive()
    }
}

struct Transition(Arc<Registry>);

impl Drop for Transition {
    fn drop(&mut self) {
        self.0.transitioning.store(false, Ordering::Release);
    }
}

impl Registry {
    // AppRuntime serializes startup/shutdown with its lifecycle lock. The
    // listener can be reachable before the restored bindings are published.
    pub(crate) fn transition(self: &Arc<Self>) -> impl Drop + use<> {
        self.transitioning.store(true, Ordering::Release);
        Transition(self.clone())
    }

    pub(crate) fn transitioning(&self) -> bool {
        self.transitioning.load(Ordering::Acquire)
    }

    pub(super) fn new(sources: &Upstreams, vault: Arc<Vault>) -> Self {
        let registry = Self {
            transitioning: AtomicBool::new(false),
            bindings: RwLock::default(),
            keys: RwLock::default(),
            vault: Some(vault),
        };
        registry.sync_keys(sources);
        registry
    }

    pub(super) fn sync_keys(&self, sources: &Upstreams) {
        let mut keys = self
            .keys
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let owners = std::iter::once(None).chain(sources.agent_keys.keys().copied().map(Some));
        *keys = owners
            .filter_map(|owner| {
                let source = sources.effective(PRESET, owner).ok()?;
                if !source.is_preset() || source.credential_version.is_none() {
                    return None;
                }
                let denied = keys
                    .get(&owner)
                    .is_some_and(|old| old.denied && old.source == source);
                Some((owner, SavedKey { source, denied }))
            })
            .collect();
    }

    fn local_source(&self, agent: Option<Agent>) -> Option<Upstream> {
        let keys = self.keys.read().ok()?;
        // A denied or locked dedicated key must not charge a different account.
        let key = keys.get(&agent).or_else(|| keys.get(&None))?;
        let selected = (!key.denied).then(|| key.source.clone());
        drop(keys);
        selected
    }

    pub(crate) const fn has_key_store(&self) -> bool {
        self.vault.is_some()
    }

    pub(crate) async fn local_headers(
        &self,
        agent: Option<Agent>,
    ) -> Result<HeaderMap, &'static str> {
        const MISSING: &str = "Turbo 没有可用的密钥，请设置智能体专属密钥或全局密钥。";
        let vault = self.vault.clone().ok_or(MISSING)?;
        let source = self.local_source(agent).ok_or(MISSING)?;
        let (source, headers) = tokio::task::spawn_blocking(move || {
            let headers = source.headers(&vault);
            (source, headers)
        })
        .await
        .map_err(|_| MISSING)?;
        if self.local_source(agent).as_ref() != Some(&source) {
            return Err("Turbo 密钥已更改，请重新请求。");
        }
        headers.map_err(|_| {
            if cfg!(target_os = "macos") {
                "Turbo 无法读取已保存的密钥，请检查本机密钥文件。"
            } else {
                "Turbo 无法读取已保存的密钥，请检查系统凭据库。"
            }
        })
    }

    pub(crate) fn find(&self, id: &str) -> Option<Arc<Binding>> {
        self.bindings
            .read()
            .ok()?
            .get(id)
            .filter(|item| item.active.load(Ordering::Acquire))
            .cloned()
    }
    pub(crate) fn active_cove_bindings(&self) -> Vec<Arc<Binding>> {
        self.bindings
            .read()
            .map(|entries| {
                entries
                    .values()
                    .filter(|b| b.active.load(Ordering::Acquire) && b.source.is_preset())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }
    pub(super) fn locked(&self, id: &str) -> bool {
        self.bindings.read().is_ok_and(|map| {
            map.get(id)
                .is_some_and(|b| !b.active.load(Ordering::Acquire))
        })
    }
    pub(super) fn reactivate(&self, id: &str, version: &str) -> bool {
        let Some(binding) = self
            .bindings
            .read()
            .ok()
            .and_then(|map| map.get(id).cloned())
        else {
            return false;
        };
        if binding.version != version
            || !binding
                .source
                .headers(&binding.vault)
                .is_ok_and(|headers| binding.matches_auth(&headers))
        {
            return false;
        }
        binding.active.store(true, Ordering::Release);
        true
    }
    pub(super) fn publish(&self, id: &str, next: Option<Binding>) {
        let mut entries = self
            .bindings
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(old) = entries.remove(id) {
            old.active.store(false, Ordering::Release);
        }
        if let Some(binding) = next {
            entries.insert(id.to_owned(), Arc::new(binding));
        }
    }
    pub(super) fn invalidate(&self, source: &str) {
        if let Ok(mut keys) = self.keys.write() {
            for key in keys.values_mut().filter(|key| key.source.scope() == source) {
                key.denied = true;
            }
        }
        let mut entries = self
            .bindings
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries.retain(|_, item| {
            if item.source.scope() == source {
                item.active.store(false, Ordering::Release);
                false
            } else {
                true
            }
        });
    }
}
