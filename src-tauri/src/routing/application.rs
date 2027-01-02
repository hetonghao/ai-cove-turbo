//! Desktop configuration manager. All mutating calls share the runtime lifecycle
//! and catalog locks. Preview tickets identify a specific selection and file revisions.
use super::{
    ApiFormat, Result,
    adapters::{Agent, CatalogOption, Dialect, Selection},
    candidates::{Candidate, Catalog, Discovery, DiscoveryError},
    document::{Document, Ownership},
    read_json,
    registry::{Binding, Registry},
    save_json,
    upstreams::{DiscoveryKeys, KeyAccess, PRESET, Upstream, Upstreams, Vault, random_id},
};
use crate::cc_switch::apps::VisibleApps;
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Request {
    pub agent: Agent,
    pub upstream_id: String,
    pub revision: u64,
    pub model_ids: Vec<String>,
    pub remove_ids: Vec<String>,
    pub default_id: Option<String>,
    pub roles: BTreeMap<String, String>,
    pub overrides: BTreeMap<String, ApiFormat>,
    pub catalog_options: Option<Vec<CatalogOption>>,
    pub keep_codex_models: bool,
    pub project: Option<PathBuf>,
    pub dialect: Dialect,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            agent: Agent::Codex,
            upstream_id: PRESET.to_owned(),
            revision: 0,
            model_ids: vec![],
            remove_ids: vec![],
            default_id: None,
            roles: BTreeMap::new(),
            overrides: BTreeMap::new(),
            catalog_options: None,
            keep_codex_models: false,
            project: None,
            dialect: Dialect::Auto,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    schema_version: u32,
    #[cfg(any(test, target_os = "macos", windows))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codex_token: Option<super::upstreams::SealedToken>,
    credential_version: String,
    selection: Selection,
    version: String,
    files: Vec<Ownership>,
    resume: bool,
    restored: BTreeMap<PathBuf, Vec<(Vec<String>, String)>>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TargetStatus {
    id: String,
    selection: Selection,
    version: String,
    active: bool,
    attached: bool,
    problem: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct State {
    pub(super) catalog: Catalog,
    #[cfg(target_os = "macos")]
    private_key_file: bool,
    vault_issue: Option<&'static str>,
    migration_pending: usize,
    global_key: bool,
    setup_required: bool,
    pub(super) targets: Vec<TargetStatus>,
    agents: Vec<Value>,
    problems: BTreeMap<String, String>,
    endpoint: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    pub ticket: String,
    pub target_id: String,
    files: Vec<Value>,
    routes: Vec<Value>,
    warnings: Vec<String>,
    selection: Selection,
    unchanged: bool,
    changes: Value,
}
type FileRevisions = BTreeMap<PathBuf, Option<String>>;

struct PendingPreview {
    selection: Selection,
    previous: Option<String>,
    source: Upstream,
    catalog_revision: u64,
    revisions: FileRevisions,
}

struct DiscoveryEvidence {
    credential_version: Option<String>,
    observed: std::time::Instant,
    denied: bool,
    formats: BTreeMap<String, Vec<String>>,
}

pub(crate) struct Manager {
    root: PathBuf,
    home: PathBuf,
    catalog_recovery: PathBuf,
    vault: Arc<Vault>,
    websockets: bool,
    legacy_codex: bool,
    skip_codex: bool,
    endpoint: Option<String>,
    pub registry: Arc<Registry>,
    catalog: Option<Catalog>,
    sources: Upstreams,
    discovery_keys: DiscoveryKeys,
    discovering: BTreeMap<String, String>,
    evidence: BTreeMap<String, DiscoveryEvidence>,
    targets: BTreeMap<String, Receipt>,
    previews: BTreeMap<String, PendingPreview>,
    removal: Option<removal::PendingRemoval>,
    staged_edits: Option<removal::StagedEdits>,
    waiting_for_recovery: std::collections::BTreeSet<Agent>,
    key_notes: BTreeMap<Agent, String>,
    problems: BTreeMap<String, String>,
}
impl std::fmt::Debug for Manager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Manager")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}
impl Manager {
    pub(crate) fn vault_issue(&self) -> Option<&'static str> {
        self.vault.issue()
    }

    pub(crate) fn has_problems(&self) -> bool {
        !self.problems.is_empty()
    }
    pub(crate) fn codex_binding(&self) -> Option<Result<Arc<Binding>>> {
        let (id, _) = self
            .targets
            .iter()
            .find(|(_, r)| r.selection.agent == Agent::Codex && !r.files.is_empty())?;
        Some(self.registry.find(id).ok_or_else(|| {
            self.problems
                .get(id)
                .cloned()
                .unwrap_or_else(|| "Codex 接入暂停，请在智能体页重新应用".into())
        }))
    }
    pub(crate) fn native_codex_uses_root(&self, config: &Path) -> bool {
        let Some(Ok(binding)) = self.codex_binding() else {
            return false;
        };
        binding.native
            && self.targets.get(&binding.target_id).is_some_and(|r| {
                r.files
                    .iter()
                    .any(|file| file.path == config && file.matches_disk())
            })
            && Document::load(config, super::document::Kind::Toml)
                .is_ok_and(|doc| doc.value.get("profile").is_none())
    }
    pub(crate) fn codex_assignment_pending_or_active(&self) -> bool {
        self.targets.values().any(|r| {
            r.selection.agent == Agent::Codex
                && !r.selection.native
                && (r.resume || !r.files.is_empty())
        })
    }
    pub(crate) fn codex_bound(&self) -> bool {
        self.targets.values().any(|r| {
            r.selection.agent == Agent::Codex && !r.selection.native && !r.files.is_empty()
        })
    }
    pub(crate) fn new(home: PathBuf, data: &Path) -> Self {
        let root = data.join("routing");
        let mut problems = BTreeMap::new();
        let sources = Upstreams::open(&root.join("upstreams.json")).unwrap_or_else(|e| {
            problems.insert("upstreams".to_owned(), e);
            Upstreams::empty()
        });
        let vault = Arc::new(Vault::new(&root));
        let registry = Arc::new(Registry::new(&sources, vault.clone()));
        Self {
            home,
            root,
            catalog_recovery: crate::catalog::recovery_path(data),
            vault,
            websockets: true,
            legacy_codex: false,
            skip_codex: false,
            endpoint: None,
            registry,
            catalog: None,
            sources,
            discovery_keys: DiscoveryKeys::default(),
            discovering: BTreeMap::new(),
            evidence: BTreeMap::new(),
            targets: BTreeMap::new(),
            previews: BTreeMap::new(),
            removal: None,
            staged_edits: None,
            waiting_for_recovery: std::collections::BTreeSet::new(),
            key_notes: BTreeMap::new(),
            problems,
        }
    }
    fn catalog(&self) -> Result<&Catalog> {
        self.catalog.as_ref().ok_or_else(|| {
            self.problems
                .get("catalog")
                .cloned()
                .unwrap_or_else(|| "正在读取模型候选".into())
        })
    }
    fn set_catalog(&mut self, book: Result<Catalog>) -> Result<()> {
        match book {
            Ok(book) => {
                if self.catalog.as_ref() != Some(&book) {
                    self.previews.clear();
                }
                self.catalog = Some(book);
                self.problems.remove("catalog");
                Ok(())
            }
            Err(e) => {
                self.catalog = None;
                self.problems.insert("catalog".into(), e.clone());
                Err(e)
            }
        }
    }
    pub(crate) fn migrate(&mut self, source: &str) -> Result<()> {
        let path = self.root.join("candidates.json");
        let result = Catalog::open(
            &path,
            &crate::catalog::fixed_catalog_path(&self.home),
            source,
        );
        match result {
            Err(reason) => self.save_pending_migration(&reason),
            Ok(book) => {
                self.problems.remove("legacy");
                self.set_catalog(book.unified(&path))
            }
        }
    }
    fn save_pending_migration(&mut self, reason: &str) -> Result<()> {
        let book = Catalog::deferred(&self.root.join("candidates.json"));
        if book.as_ref().is_ok_and(|c| c.pending_legacy) {
            self.problems.insert(
                "legacy".into(),
                format!("{reason}。其他智能体可继续使用独立清单。"),
            );
        }
        self.set_catalog(book)
    }
    pub(crate) fn defer_migration(&mut self) {
        let _ = self.save_pending_migration("旧版写入尚未恢复，请先修复 Codex 目录");
    }
    pub(crate) fn prefer_websockets(&mut self, enabled: bool) {
        if self.websockets != enabled {
            self.websockets = enabled;
            self.previews
                .retain(|_, p| p.selection.agent != Agent::Codex);
        }
    }
    pub(crate) fn listen(&mut self, endpoint: &str) {
        self.endpoint = Some(endpoint.trim_end_matches("/v1").to_owned());
    }
    pub(crate) fn refresh(&mut self) -> State {
        let catalog_path = self.root.join("candidates.json");
        if catalog_path.is_file()
            && self
                .catalog
                .as_ref()
                .is_none_or(|c| c.check_current(&catalog_path).is_err())
        {
            self.previews.clear();
            let _ = self.set_catalog(
                Catalog::read(&catalog_path).and_then(|c| c.ok_or_else(|| "清单不可用".to_owned())),
            );
        }
        let source_path = self.root.join("upstreams.json");
        if self.sources.check_current(&source_path).is_err()
            || self.problems.contains_key("upstreams")
        {
            self.discovery_keys.clear();
            self.previews.clear();
            let next = Upstreams::open(&source_path);
            for (id, r) in &self.targets {
                let agent = Some(r.selection.agent);
                let source = &r.selection.upstream_id;
                if !next.as_ref().is_ok_and(|n| {
                    n.effective(source, agent) == self.sources.effective(source, agent)
                }) {
                    self.registry.publish(id, None);
                    self.problems
                        .insert(id.clone(), "密钥设置已在外部更改，请重新应用".into());
                }
            }
            match next {
                Ok(sources) => {
                    self.registry.sync_keys(&sources);
                    self.sources = sources;
                    self.problems.remove("upstreams");
                }
                Err(err) => {
                    self.registry.sync_keys(&Upstreams::empty());
                    self.problems.insert("upstreams".into(), err);
                }
            }
        }
        for (id, r) in &mut self.targets {
            if self.registry.locked(id) {
                self.problems.insert(
                    id.clone(),
                    if cfg!(target_os = "macos") {
                        "本机密钥不可用或已变化，接入暂停。请检查密钥文件后重试。"
                    } else {
                        "系统凭据不可用或已变化，接入暂停。解锁后重试或重新设置密钥"
                    }
                    .into(),
                );
            }
            if self.registry.find(id).is_some()
                && !r
                    .files
                    .iter_mut()
                    .all(|file| file.refresh(&mut r.selection))
            {
                self.registry.publish(id, None);
                self.problems.insert(
                    id.clone(),
                    "受管字段已在外部修改，接入暂停，请核对后解除接入".into(),
                );
            }
        }
        self.state()
    }
    #[cfg(test)]
    pub(crate) fn client_providers(
        &self,
        agent: Agent,
    ) -> Result<Vec<super::adapters::ProviderSummary>> {
        agent.providers(&self.home)
    }
    pub(crate) fn save_visible_agents(&self, visible: &VisibleApps) -> Result<()> {
        if !Agent::ALL
            .iter()
            .any(|&app| app.available_in_release() && visible.is_visible(app))
        {
            return Err("请至少保留一个智能体".into());
        }
        save_json(&self.root.join("visible-apps.json"), visible)
    }

    pub(crate) fn state(&self) -> State {
        let mut problems = self.problems.clone();
        let saved = read_json::<VisibleApps>(&self.root.join("visible-apps.json")).unwrap_or_else(
            |error| {
                problems.insert("visibleApps".into(), error);
                None
            },
        );
        let mut agents = Agent::inventory(&self.home, saved.as_ref());
        let global_key = self
            .sources
            .get(PRESET)
            .is_ok_and(|source| source.credential_version.is_some());
        for row in &mut agents {
            let Ok(agent) = serde_json::from_value::<Agent>(row["id"].clone()) else {
                continue;
            };
            let native_id = agent.native_id();
            let assigned = self
                .targets
                .get(&native_id)
                .is_some_and(|r| !r.selection.native);
            if assigned
                && agent == Agent::Codex
                && let Some(receipt) = self
                    .targets
                    .get(&native_id)
                    .filter(|r| !r.files.is_empty() && r.selection.default_id.is_none())
            {
                row["inheritedDefault"] =
                    json!(self.assigned_default(&receipt.selection).ok().flatten());
            }
            if !assigned {
                if let Some(binding) = self.registry.find(&native_id) {
                    row["nativeVersion"] = json!(binding.version);
                }
                row["modeProblem"] = json!(self.problems.get(&native_id));
            }
            row["keyNotice"] = json!(self.key_notes.get(&agent));
            if self.waiting_for_recovery.contains(&agent) {
                row["error"] = json!(self.problems.get("references"));
            }
            row["keySource"] = json!(if self.sources.agent_keys.contains_key(&agent) {
                "agent"
            } else if global_key {
                "global"
            } else {
                "none"
            });
            row["keyImported"] = json!(
                self.sources.agent_keys.contains_key(&agent)
                    && !self.sources.key_choices.contains(&agent)
            );
            if row["detected"] == true && !assigned {
                match agent.inspection(
                    &self.home,
                    self.endpoint.as_deref().unwrap_or("http://127.0.0.1:44175"),
                    false,
                ) {
                    Ok(info) => row["native"] = json!(info),
                    Err(error) => row["error"] = json!(error),
                }
            }
        }
        let catalog = self.catalog().cloned().unwrap_or_else(|error| {
            problems.insert("catalog".into(), error);
            Catalog::empty()
        });
        State {
            catalog,
            #[cfg(target_os = "macos")]
            private_key_file: true,
            vault_issue: self.vault_issue(),
            migration_pending: self.vault.migration_pending(),
            global_key,
            setup_required: !global_key
                && self.endpoint.is_some()
                && !self.root.join("setup-complete.json").exists(),
            agents,
            problems,
            endpoint: self.endpoint.clone(),
            targets: self
                .targets
                .iter()
                .filter(|(_, r)| !r.selection.native)
                .map(|(id, r)| TargetStatus {
                    id: id.clone(),
                    selection: r.selection.clone(),
                    version: r.version.clone(),
                    active: self.registry.find(id).is_some(),
                    attached: !r.files.is_empty(),
                    problem: self.problems.get(id).cloned(),
                })
                .collect(),
        }
    }
    pub(crate) fn save_candidates(&mut self, revision: u64, models: Vec<Candidate>) -> Result<()> {
        if let Some(problem) = self.problems.get("references") {
            return Err(problem.clone());
        }
        for row in &models {
            if row.upstream_id != "legacy" {
                self.sources.get(&row.upstream_id)?;
            }
        }
        self.catalog = Some(self.catalog()?.replace(
            &self.root.join("candidates.json"),
            revision,
            models,
        )?);
        self.previews.clear();
        Ok(())
    }
    pub(crate) fn finish_setup(&self) -> Result<()> {
        save_json(&self.root.join("setup-complete.json"), &true)
    }
    fn agent_key(&mut self, agent: Agent) -> Result<String> {
        self.sources
            .check_current(&self.root.join("upstreams.json"))?;
        let source = self.sources.effective(PRESET, Some(agent))?;
        // A removed agent key must never silently resolve to the current global key.
        if source.owner != Some(agent) {
            return Err("这把专属密钥已移除，请重新选择或手动填写。".into());
        }
        self.discovery_keys
            .read(&source, &self.vault, KeyAccess::Authorized)
    }
    pub(crate) fn use_agent_key_as_global(&mut self, agent: Agent) -> Result<()> {
        let key = self.agent_key(agent)?;
        self.set_key(None, Some(&key))
    }
    pub(crate) fn setup_discovery(
        &mut self,
        agent: Option<Agent>,
        api_key: Option<String>,
    ) -> Result<(Upstream, HeaderMap, String)> {
        let key = match (agent, api_key) {
            (Some(app), None) => self.agent_key(app)?,
            (None, Some(key)) => key.trim().to_owned(),
            _ => return Err("请选择一把专属密钥或手动填写全局密钥。".into()),
        };
        let seq = random_id()?;
        self.set_key(None, Some(&key))?;
        let source = self.sources.effective(PRESET, None)?;
        let headers = source.headers_for_key(key)?;
        self.discovering.insert(source.scope(), seq.clone());
        Ok((source, headers, seq))
    }
    fn confirm_codex_key(&mut self, owner: Option<Agent>, value: &str) -> Result<bool> {
        let Some(binding) = self.registry.find(&Agent::Codex.native_id()) else {
            return Ok(false);
        };
        let source = &binding.source;
        // A dedicated key and an inherited global key are different grants,
        // even when their values happen to be identical.
        if source.owner != owner
            || !self.is_current(source)
            || self.check_access(source).is_err()
            || !source
                .headers_for_key(value.into())
                .is_ok_and(|auth| binding.matches_auth(&auth))
            || !source.secret(&self.vault).is_ok_and(|saved| saved == value)
        {
            return Ok(false);
        }
        let path = self.root.join("upstreams.json");
        self.sources.check_current(&path)?;
        if let Some(agent) = owner {
            if !self.sources.key_choices.contains(&agent) {
                let mut confirmed = self.sources.clone();
                confirmed.key_choices.insert(agent);
                save_json(&path, &confirmed)?;
                self.sources = confirmed;
            }
            self.key_notes.remove(&agent);
        } else {
            self.finish_setup()?;
        }
        self.discovery_keys.remember(source, &self.vault, value);
        Ok(true)
    }

    pub(crate) fn set_key(&mut self, agent: Option<Agent>, key: Option<&str>) -> Result<()> {
        if let Some(value) = key
            && self.confirm_codex_key(agent, value.trim())?
        {
            return Ok(());
        }
        self.sources.set_key(
            &self.root.join("upstreams.json"),
            &self.vault,
            agent,
            key,
            true,
        )?;
        self.registry.sync_keys(&self.sources);
        self.previews.retain(|_, p| {
            self.sources
                .effective(&p.source.id, Some(p.selection.agent))
                .as_ref()
                == Ok(&p.source)
        });
        let scope = agent.map_or_else(|| PRESET.to_owned(), |a| format!("{PRESET}@{}", a.id()));
        self.discovery_keys.forget(&scope);
        if let Some(value) = key {
            let source = self.sources.effective(PRESET, agent)?;
            self.discovery_keys
                .remember(&source, &self.vault, value.trim());
        }
        self.discovering.remove(&scope);
        self.evidence.remove(&scope);
        for (id, r) in &self.targets {
            if !r.selection.native
                && r.selection.upstream_id == PRESET
                && self
                    .sources
                    .effective(PRESET, Some(r.selection.agent))?
                    .credential_version
                    .as_ref()
                    != Some(&r.credential_version)
            {
                self.registry.publish(id, None);
                self.problems
                    .insert(id.clone(), "密钥已更改，请重新预览并确认应用".into());
            }
        }
        if let Some(agent) = agent {
            self.key_notes.remove(&agent);
        }
        self.refresh_key_routes(agent)?;
        if agent.is_none() && key.is_some() {
            self.finish_setup()?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn save_upstream(&mut self, input: super::NewUpstream) -> Result<String> {
        if input.id.as_deref() == Some(PRESET) {
            self.set_key(None, Some(&input.api_key))?;
            return Ok(PRESET.to_owned());
        }
        self.sources
            .save(&self.root.join("upstreams.json"), &self.vault, input)
    }
    fn invalidate_source(&mut self, scope: &str, reason: &str) {
        self.registry.invalidate(scope);
        self.discovery_keys.forget(scope);
        self.discovering.remove(scope);
        self.evidence.remove(scope);
        self.previews.retain(|_, p| p.source.scope() != scope);
        for (key, r) in &self.targets {
            if self
                .sources
                .effective(&r.selection.upstream_id, Some(r.selection.agent))
                .is_ok_and(|u| u.scope() == scope)
            {
                self.problems.insert(key.clone(), reason.into());
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn remove_upstream(&mut self, id: &str) -> Result<()> {
        let book = self.catalog()?;
        book.check_current(&self.root.join("candidates.json"))?;
        if self.targets.values().any(|r| r.selection.upstream_id == id)
            || book.models.iter().any(|m| m.upstream_id == id)
        {
            return Err("该上游仍在使用，请先解除对应接入并移除候选".into());
        }
        self.sources
            .remove(&self.root.join("upstreams.json"), &self.vault, id)?;
        self.invalidate_source(id, "上游已移除");
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn revoke(&mut self, id: &str) -> Result<()> {
        self.invalidate_source(id, "密钥已停用");
        self.sources
            .revoke(&self.root.join("upstreams.json"), &self.vault, id)
    }
    #[cfg(test)]
    pub(crate) fn discovery(&mut self, id: &str) -> Result<(Upstream, HeaderMap, String)> {
        if id != PRESET {
            return Err("只支持 AI Cove".into());
        }
        self.discover_for(None)
    }
    pub(crate) fn discover_for(
        &mut self,
        agent: Option<Agent>,
    ) -> Result<(Upstream, HeaderMap, String)> {
        self.begin_discovery(agent, KeyAccess::Silent)
    }

    pub(crate) fn authorize_discovery(&mut self) -> Result<(Upstream, HeaderMap, String)> {
        self.begin_discovery(None, KeyAccess::Authorized)
    }

    fn begin_discovery(
        &mut self,
        agent: Option<Agent>,
        access: KeyAccess,
    ) -> Result<(Upstream, HeaderMap, String)> {
        self.sources
            .check_current(&self.root.join("upstreams.json"))?;
        let source = self.sources.effective(PRESET, agent)?;
        let key = self.discovery_keys.read(&source, &self.vault, access)?;
        let headers = source.headers_for_key(key)?;
        let seq = random_id()?;
        self.discovering.insert(source.scope(), seq.clone());
        Ok((source, headers, seq))
    }
    pub(crate) fn finish_discovery(
        &mut self,
        source: &Upstream,
        seq: &str,
        result: std::result::Result<Discovery, DiscoveryError>,
    ) -> Result<Discovery> {
        if self.discovering.get(&source.scope()).map(String::as_str) != Some(seq)
            || !self.is_current(source)
        {
            return Err("发现期间上游或凭据已变更，请重新获取".into());
        }
        self.sources
            .check_current(&self.root.join("upstreams.json"))?;
        self.discovering.remove(&source.scope());
        self.previews
            .retain(|_, p| p.source.scope() != source.scope());
        let denied = matches!(result, Err(DiscoveryError::Unauthorized));
        if denied {
            self.invalidate_source(&source.scope(), "上游拒绝了该凭据，请重新设置密钥");
        }
        if result.is_ok() || denied || !self.evidence.get(&source.scope()).is_some_and(|e| e.denied)
        {
            let formats = result
                .as_ref()
                .ok()
                .into_iter()
                .flat_map(|d| &d.models)
                .map(|m| (m.raw_model_id.clone(), m.advertised_formats.clone()))
                .collect();
            self.evidence.insert(
                source.scope(),
                DiscoveryEvidence {
                    credential_version: source.credential_version.clone(),
                    observed: std::time::Instant::now(),
                    denied,
                    formats,
                },
            );
        }
        result.map_err(|e| e.to_string())
    }
    fn check_access(&self, source: &Upstream) -> Result<Option<&DiscoveryEvidence>> {
        let evidence = self
            .evidence
            .get(&source.scope())
            .filter(|e| e.credential_version == source.credential_version);
        if evidence.is_some_and(|e| e.denied) {
            return Err(DiscoveryError::Unauthorized.to_string());
        }
        Ok(evidence.filter(|e| e.observed.elapsed() < std::time::Duration::from_secs(300)))
    }
    pub(crate) fn is_current(&self, source: &Upstream) -> bool {
        self.sources.effective(&source.id, source.owner).as_ref() == Ok(source)
    }

    fn selection(&self, request: &Request) -> Result<Selection> {
        let catalog = self.catalog()?;
        if request.agent == Agent::Codex && catalog.pending_legacy {
            return Err("请先修复待迁入的 Codex 目录，再应用到 Codex".into());
        }
        if request.revision != catalog.revision {
            return Err("候选有变更，请先刷新".into());
        }
        let mut choice = Selection {
            native: false,
            custom_order: false,
            catalog_options: vec![],
            agent: request.agent,
            websockets: request.agent == Agent::Codex
                && self.websockets
                && self.sources.get(&request.upstream_id)?.is_preset(),
            upstream_id: request.upstream_id.clone(),
            models: vec![],
            roles: request.roles.clone(),
            default_id: request.default_id.clone(),
            project: request.project.clone(),
            dialect: request.dialect,
        };
        if let Some(previous) = self
            .targets
            .get(&choice.id())
            .filter(|r| !r.selection.native && r.selection.upstream_id == choice.upstream_id)
        {
            choice.models.clone_from(&previous.selection.models);
            choice.custom_order =
                previous.selection.custom_order && request.catalog_options.is_none();
            choice
                .catalog_options
                .clone_from(&previous.selection.catalog_options);
            choice
                .models
                .retain(|m| !request.remove_ids.contains(&m.candidate_id));
            if choice.default_id.is_none() {
                choice.default_id.clone_from(&previous.selection.default_id);
            }
            for (k, v) in &previous.selection.roles {
                choice.roles.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        choice.default_id = choice.default_id.filter(|id| !id.is_empty());
        choice.roles.retain(|_, id| !id.is_empty());
        for id in &request.model_ids {
            if request.remove_ids.contains(id) {
                return Err("同一模型不能同时应用和移除".into());
            }
            let model = catalog
                .models
                .iter()
                .find(|m| &m.candidate_id == id)
                .ok_or("所选候选已变化")?
                .clone();
            if let Some(existing) = choice.models.iter_mut().find(|m| &m.candidate_id == id) {
                *existing = model;
            } else {
                choice.models.push(model);
            }
        }
        for (id, format) in &request.overrides {
            let row = choice
                .models
                .iter_mut()
                .find(|m| &m.candidate_id == id)
                .ok_or("无法覆盖未选择的模型")?;
            row.api_format = Some(*format);
        }
        if !choice.custom_order {
            catalog.sort_models(&mut choice.models);
        }
        choice.update_catalog_options(request.catalog_options.as_deref())?;
        if request.keep_codex_models {
            self.keep_codex_models(&mut choice)?;
            if !choice.custom_order {
                catalog.sort_models(&mut choice.models);
            }
            choice.update_catalog_options(None)?;
        }
        choice.validate()?;
        Ok(choice)
    }

    fn target_path(&self, id: &str) -> PathBuf {
        self.root.join("targets").join(format!("{id}.json"))
    }
    fn journal(&self, id: &str) -> PathBuf {
        self.root.join("pending").join(format!("{id}.json"))
    }
    fn client_documents(&self, selection: &Selection) -> Result<Vec<Document>> {
        let mut docs = selection.documents(&self.home, false)?;
        if let Some(stage) = &self.staged_edits
            && !stage.contains_target(&selection.id())
        {
            stage.overlay(&mut docs)?;
        }
        Ok(docs)
    }

    fn restore_documents(&self, docs: &mut [Document], receipt: &Receipt) -> Result<bool> {
        let mut conflict = false;
        for owned in &receipt.files {
            let doc = docs
                .iter_mut()
                .find(|d| d.path == owned.path)
                .ok_or("配置路径已发生变化，需先恢复原目标")?;
            if receipt.selection.native
                && !receipt.credential_version.is_empty()
                && !owned.matches_document(doc)
            {
                return Err("地址或认证已在外部修改。请核对原地址与密钥的归属后再恢复。".into());
            }
            conflict |= doc.restore(owned, &self.vault)?;
        }
        Ok(conflict)
    }

    fn docs(&self, selection: &Selection) -> Result<Vec<Document>> {
        let mut docs = self.client_documents(selection)?;
        if let Some(receipt) = self.targets.get(&selection.id())
            && self.restore_documents(&mut docs, receipt)?
        {
            return Err("所管理的字段已被外部修改，已保留外部值。请先解除接入".into());
        }
        Ok(docs)
    }
    fn render(&self, s: &Selection, token: &str) -> Result<Vec<Document>> {
        let docs = self.docs(s)?;
        self.render_documents(s, docs, token)
    }
    fn released_codex_catalog(
        &self,
        selection: &Selection,
        docs: &[Document],
    ) -> Option<crate::catalog::ReleasedCatalog> {
        if selection.agent != Agent::Codex || selection.native || selection.upstream_id != PRESET {
            return None;
        }
        let saved = self.targets.get(&selection.id())?;
        if !saved.resume || saved.selection.native || saved.selection.upstream_id != PRESET {
            return None;
        }
        let [cfg, catalog] = docs else { return None };
        crate::catalog::released_assignment_catalog(
            &self.catalog_recovery,
            &cfg.path,
            &catalog.path,
            &cfg.value,
        )
    }
    fn render_documents(
        &self,
        s: &Selection,
        mut docs: Vec<Document>,
        token: &str,
    ) -> Result<Vec<Document>> {
        if s.agent == Agent::Dsh {
            // DSH applies the home patch after its profile. A later override wins even
            // when a profile was just written. Exports and release stay available.
            let root = docs
                .first()
                .and_then(|d| d.path.parent())
                .ok_or("缺少 DeepSeek Harness 目录")?;
            let home_patch = root.join("cordis.patch.yml");
            if let Some(raw) = super::transaction::read_current(&home_patch)? {
                let text =
                    std::str::from_utf8(&raw).map_err(|_| "DeepSeek Harness 全局补丁编码无效")?;
                if crate::cc_switch::yaml::entries(text.trim_start_matches('\u{feff}'))?
                    .iter()
                    .any(|row| {
                        row.get("id").and_then(yaml_serde::Value::as_str) == Some("llm-pi-ai")
                            && row.get("config").is_some_and(|v| !v.is_null())
                    })
                {
                    return Err(format!(
                        "{} 中的全局配置会覆盖供应商，请先核对或仅导出",
                        home_patch.display()
                    ));
                }
            }
        }
        let endpoint = self.endpoint.as_ref().ok_or("本地通道尚未启动")?;
        if let Some(released) = self.released_codex_catalog(s, &docs)
            && let [cfg, _] = docs.as_mut_slice()
        {
            // Stage the handoff in the same transaction as the provider and models.
            // The original values stay in the assignment's backup for release.
            cfg.remove(&["model_catalog_json"])?;
            if released.per_model {
                cfg.remove(&["model_context_window"])?;
            }
        }
        s.project_into(&mut docs, &format!("{endpoint}/t/{}", s.id()), token)?;
        for doc in &docs {
            for (other, r) in &self.targets {
                if other == &s.id() {
                    continue;
                }
                for owner in r.files.iter().filter(|file| file.path == doc.path) {
                    if owner.keys().any(|k| doc.owns(k)) {
                        return Err("目标字段由另一项接入管理，需先解除原接入".into());
                    }
                }
            }
        }
        Ok(docs)
    }
    pub(crate) fn export(&self, request: &Request) -> Result<Vec<Value>> {
        let s = self.selection(request)?;
        self.export_selection(&s)
    }
    fn export_selection(&self, s: &Selection) -> Result<Vec<Value>> {
        let source = self.sources.get(&s.upstream_id)?;
        let base = if source.is_preset() {
            self.endpoint.as_deref().unwrap_or("http://127.0.0.1:44175")
        } else {
            source.root.as_str()
        };
        let mut docs = s.documents(&self.home, true)?;
        s.project_into(&mut docs, base, "YOUR_API_KEY")?;
        docs.into_iter().filter(|d|!d.changes().is_empty()).map(|doc|{
            let content=String::from_utf8(doc.render()?).map_err(|_|"无法导出配置片段")?;
            Ok(json!({"path":doc.path,"content":content,"restore":"仅合并上列字段，撤销时恢复这些字段先前的值。"}))
        }).collect()
    }
    pub(crate) fn preview(&mut self, request: &Request) -> Result<Preview> {
        let selection = self.selection(request)?;
        let source = self
            .sources
            .effective(&selection.upstream_id, Some(selection.agent))?;
        if source.credential_version.is_none() {
            return Err("请先设置全局密钥或智能体专属密钥，也可选择仅导出".into());
        }
        let evidence = self.check_access(&source)?;
        let id = selection.id();
        let docs = self.render(&selection, "TURBO_LOCAL_PLACEHOLDER")?;
        let mut files = vec![];
        let mut revisions = BTreeMap::new();
        for doc in docs {
            revisions.insert(doc.path.clone(), doc.revision());
            if !doc.changes().is_empty() {
                doc.render()?;
                files.push(json!({"path":doc.path,"fields":doc.changes()}));
            }
        }
        let mut warnings = vec![];
        if matches!(selection.agent, Agent::Agy | Agent::Gemini)
            && selection
                .agent
                .inspection(
                    &self.home,
                    self.endpoint.as_deref().unwrap_or_default(),
                    false,
                )?
                .official_login
        {
            warnings.push(
                "当前使用官方登录。确认后这个智能体将改用 AI Cove，切回原生直连可恢复原配置。"
                    .into(),
            );
        }
        let mut routes = vec![];
        for m in &selection.models {
            let api = m.api_format.ok_or("未选择协议")?;
            if selection.agent == Agent::Agy
                && api == ApiFormat::GeminiNative
                && m.raw_model_id == "gemini-2.5-flash"
            {
                warnings.push("在 Antigravity CLI 1.6.4 的本机测试中，gemini-2.5-flash 启动会话超时。请确认当前版本支持此模型。".into());
            }
            let declared = evidence
                .and_then(|entry| entry.formats.get(&m.raw_model_id))
                .map_or(&[][..], Vec::as_slice);
            if declared.is_empty() {
                warnings.push(format!(
                    "{} 的上游可用性尚未验证，请核对端点后勾选",
                    m.raw_model_id
                ));
            } else if !declared.iter().any(|a| ApiFormat::parse(a) == Ok(api)) {
                warnings.push(format!(
                    "{} 的接口与目录提示不同，实际可用性待验证",
                    m.raw_model_id
                ));
            }
            let transport = if selection.websockets {
                "HTTP / WebSocket"
            } else {
                "HTTP"
            };
            routes.push(json!({
                "model":m.raw_model_id,"apiFormat":api,"transport":transport,
                "url":format!("{}{}",source.root,api.endpoint(&m.raw_model_id))
            }));
        }
        let ticket = random_id()?;
        let previous = self.targets.get(&id);
        let mut added = vec![];
        let mut updated = vec![];
        let mut retained = vec![];
        let old = previous
            .map(|r| r.selection.models.as_slice())
            .unwrap_or_default();
        for (index, row) in selection.models.iter().enumerate() {
            let options_unchanged = previous.and_then(|r| r.selection.catalog_options.get(index))
                == selection.catalog_options.get(index);
            if request.keep_codex_models && !request.model_ids.contains(&row.candidate_id) {
                retained.push(&row.raw_model_id);
                continue;
            }
            match old.iter().find(|old| old.candidate_id == row.candidate_id) {
                Some(original) if original == row && options_unchanged => {
                    retained.push(&row.raw_model_id);
                }
                Some(_) => updated.push(&row.raw_model_id),
                None => added.push(&row.raw_model_id),
            }
        }
        let removed = old
            .iter()
            .filter(|old| {
                selection
                    .models
                    .iter()
                    .all(|m| old.candidate_id != m.candidate_id)
            })
            .map(|m| &m.raw_model_id)
            .collect::<Vec<_>>();
        let changes =
            json!({"added":added,"updated":updated,"retained":retained,"removed":removed});
        let unchanged =
            previous.is_some_and(|r| r.selection == selection) && self.registry.find(&id).is_some();
        self.previews.retain(|_, p| p.selection.id() != id);
        self.previews.insert(
            ticket.clone(),
            PendingPreview {
                selection: selection.clone(),
                previous: previous.map(|r| r.version.clone()),
                source,
                catalog_revision: request.revision,
                revisions,
            },
        );
        Ok(Preview {
            ticket,
            target_id: id,
            files,
            routes,
            selection,
            warnings,
            unchanged,
            changes,
        })
    }

    pub(crate) fn apply(&mut self, ticket: &str) -> Result<String> {
        let preview = self
            .previews
            .remove(ticket)
            .ok_or("预览已失效，请重新预览")?;
        let id = preview.selection.id();
        self.catalog()?
            .check_current(&self.root.join("candidates.json"))?;
        if self.catalog()?.revision != preview.catalog_revision
            || self
                .sources
                .effective(&preview.source.id, Some(preview.selection.agent))?
                != preview.source
            || self.targets.get(&id).map(|r| &r.version) != preview.previous.as_ref()
        {
            return Err("候选、凭据或已应用版本发生变化，请重新预览".into());
        }
        let agent = preview.selection.agent;
        self.install(preview.selection, Some(&preview.revisions))?;
        self.remember_mode(agent, true)?;
        Ok(id)
    }
}

mod lifecycle;
mod native;
mod native_locks;
mod removal;
pub(crate) use removal::{CandidateRemovalPreview, DefaultPreview, RemovalPreview};

#[cfg(test)]
impl Manager {
    pub(super) fn system_reads(&self) -> usize {
        self.vault
            .system_reads
            .load(std::sync::atomic::Ordering::Relaxed)
    }
    pub(super) fn vault_reads(&self) -> usize {
        self.vault.reads.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub(super) fn set_store_locked(&self, locked: bool) {
        self.vault.set_unavailable(locked);
    }
    pub(crate) fn point_to_fixture(
        &mut self,
        addr: std::net::SocketAddr,
        private: bool,
    ) -> Result<()> {
        self.set_fixture(super::PRESET, addr, private)
    }
    pub(super) fn set_fixture(
        &mut self,
        id: &str,
        addr: std::net::SocketAddr,
        private: bool,
    ) -> Result<()> {
        self.sources
            .point_to_fixture(id, addr, &self.vault, private)?;
        self.registry.sync_keys(&self.sources);
        super::save_json(&self.root.join("upstreams.json"), &self.sources)
    }
}
