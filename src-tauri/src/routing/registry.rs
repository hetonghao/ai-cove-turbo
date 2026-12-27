//! Immutable route snapshots shared with the proxy. Replacing a binding retires
//! its token immediately. In-flight calls keep their original upstream and options.
use super::{
    ApiFormat,
    adapters::{Agent, Selection},
    digest,
    upstreams::{LOCAL_PREFIX, Upstream, Vault},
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
    pub passthrough: bool,
    // The models endpoint must return the same order as the applied selection.
    pub models: Vec<(String, ApiFormat)>,
    pub genai_models: Vec<serde_json::Value>,
    vault: Arc<Vault>,
    credential_digest: String,
    active: AtomicBool,
    token_digest: String,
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
            passthrough: selection.native && token.is_empty(),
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
            token_digest: digest(token.as_bytes()),
            responses: RwLock::default(),
            active: AtomicBool::new(true),
        }
    }

    fn authentication_digest(auth: &HeaderMap) -> String {
        auth.values()
            .next()
            .map_or_else(String::new, |value| digest(value.as_bytes()))
    }
    pub(crate) async fn authorize(self: &Arc<Self>) -> Result<HeaderMap, ()> {
        if !self.active.load(Ordering::Acquire) {
            return Err(());
        }
        if self.passthrough {
            return Ok(HeaderMap::new());
        }
        let binding = Arc::clone(self);
        let result =
            tokio::task::spawn_blocking(move || binding.source.headers(&binding.vault)).await;
        if let Ok(Ok(headers)) = result
            && Self::authentication_digest(&headers) == self.credential_digest
            && self.active.load(Ordering::Acquire)
        {
            return Ok(headers);
        }
        self.active.store(false, Ordering::Release);
        Err(())
    }
    pub(crate) fn accepts(&self, token: &str) -> bool {
        if self.passthrough {
            return self.active.load(Ordering::Acquire)
                && !token.is_empty()
                && !token.contains(LOCAL_PREFIX);
        }
        self.active.load(Ordering::Acquire)
            && token.starts_with(LOCAL_PREFIX)
            && digest(token.as_bytes()) == self.token_digest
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
#[derive(Debug, Default)]
pub(crate) struct Registry(RwLock<BTreeMap<String, Arc<Binding>>>);
impl Registry {
    pub(crate) fn find(&self, id: &str) -> Option<Arc<Binding>> {
        self.0
            .read()
            .ok()?
            .get(id)
            .filter(|item| item.active.load(Ordering::Acquire))
            .cloned()
    }
    pub(crate) fn active_cove_bindings(&self) -> Vec<Arc<Binding>> {
        self.0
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
        self.0.read().is_ok_and(|map| {
            map.get(id)
                .is_some_and(|b| !b.active.load(Ordering::Acquire))
        })
    }
    pub(super) fn publish(&self, id: &str, next: Option<Binding>) {
        let mut entries = self
            .0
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
        let mut entries = self
            .0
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
