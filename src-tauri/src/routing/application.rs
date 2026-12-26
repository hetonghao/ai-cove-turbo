//! Desktop configuration manager. All mutating calls share the runtime lifecycle
//! and catalog locks. Preview tickets identify a specific selection and file revisions.
use super::{
    ApiFormat, Result,
    adapters::{Agent, Dialect, Selection},
    candidates::{Candidate, Catalog},
    document::{Document, Ownership},
    registry::{Binding, Registry},
    upstreams::{NewUpstream, Upstream, Upstreams, Vault, random_id},
};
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
    pub project: Option<PathBuf>,
    pub dialect: Dialect,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            agent: Agent::Codex,
            upstream_id: String::new(),
            revision: 0,
            model_ids: vec![],
            remove_ids: vec![],
            default_id: None,
            roles: BTreeMap::new(),
            overrides: BTreeMap::new(),
            project: None,
            dialect: Dialect::Auto,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    schema_version: u32,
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
    problem: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct State {
    pub(super) catalog: Catalog,
    upstreams: Vec<Upstream>,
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
struct PendingPreview {
    selection: Selection,
    previous: Option<String>,
    source: Upstream,
    catalog_revision: u64,
    revisions: BTreeMap<PathBuf, Option<String>>,
}

pub(crate) struct Manager {
    root: PathBuf,
    home: PathBuf,
    vault: Vault,
    websockets: bool,
    endpoint: Option<String>,
    pub registry: Arc<Registry>,
    catalog: Option<Catalog>,
    sources: Upstreams,
    targets: BTreeMap<String, Receipt>,
    previews: BTreeMap<String, PendingPreview>,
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
    pub(crate) fn codex_bound(&self) -> bool {
        self.targets
            .values()
            .any(|r| r.selection.agent == Agent::Codex && !r.files.is_empty())
    }
    pub(crate) fn new(home: PathBuf, data: &Path) -> Self {
        let root = data.join("routing");
        let mut problems = BTreeMap::new();
        let sources = Upstreams::open(&root.join("upstreams.json")).unwrap_or_else(|e| {
            problems.insert("upstreams".to_owned(), e);
            Upstreams::empty()
        });
        Self {
            home,
            root,
            vault: Vault::default(),
            websockets: true,
            endpoint: None,
            registry: Arc::default(),
            catalog: None,
            sources,
            targets: BTreeMap::new(),
            previews: BTreeMap::new(),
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
    pub(crate) fn migrate(&mut self, source: &str) -> Result<()> {
        match Catalog::open(
            &self.root.join("candidates.json"),
            &crate::catalog::fixed_catalog_path(&self.home),
            source,
        ) {
            Ok(book) => {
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
    pub(crate) fn defer_migration(&mut self) {
        if self.root.join("candidates.json").is_file() {
            let _ = self.migrate("legacy");
        } else {
            self.problems.insert(
                "catalog".into(),
                "旧版写入尚未恢复，请先修复 Codex 目录".into(),
            );
        }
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
            let _ = self.migrate("legacy");
        }
        let source_path = self.root.join("upstreams.json");
        if self.sources.check_current(&source_path).is_err()
            || self.problems.contains_key("upstreams")
        {
            self.previews.clear();
            let next = Upstreams::open(&source_path);
            for source in &self.sources.items {
                if !next.as_ref().is_ok_and(|n| n.get(&source.id) == Ok(source)) {
                    self.registry.invalidate(&source.id);
                }
            }
            match next {
                Ok(sources) => {
                    self.sources = sources;
                    self.problems.remove("upstreams");
                }
                Err(err) => {
                    self.problems.insert("upstreams".into(), err);
                }
            }
        }
        for (id, r) in &self.targets {
            if self.registry.find(id).is_some() && r.files.iter().any(|file| !file.matches_disk()) {
                self.registry.publish(id, None);
                self.problems.insert(
                    id.clone(),
                    "受管字段已在外部修改，接入暂停，请核对后解除接入".into(),
                );
            }
        }
        self.state()
    }
    pub(crate) fn state(&self) -> State {
        let agents = Agent::ALL
            .iter()
            .map(|app| app.describe(&self.home))
            .collect();
        let mut problems = self.problems.clone();
        let catalog = self.catalog().cloned().unwrap_or_else(|error| {
            problems.insert("catalog".into(), error);
            Catalog::empty()
        });
        State {
            catalog,
            upstreams: self.sources.items.clone(),
            agents,
            problems,
            endpoint: self.endpoint.clone(),
            targets: self
                .targets
                .iter()
                .map(|(id, r)| TargetStatus {
                    id: id.clone(),
                    selection: r.selection.clone(),
                    version: r.version.clone(),
                    active: self.registry.find(id).is_some(),
                    problem: self.problems.get(id).cloned(),
                })
                .collect(),
        }
    }
    pub(crate) fn save_candidates(&mut self, revision: u64, models: Vec<Candidate>) -> Result<()> {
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
    pub(crate) fn save_upstream(&mut self, input: NewUpstream) -> Result<String> {
        if self.problems.contains_key("upstreams") {
            return Err("请先修复上游数据".into());
        }
        let id = self
            .sources
            .save(&self.root.join("upstreams.json"), &self.vault, input)?;
        self.registry.invalidate(&id);
        self.previews.clear();
        for (key, receipt) in &self.targets {
            if receipt.selection.upstream_id == id {
                self.problems
                    .insert(key.clone(), "凭据已更新，请重新应用".into());
            }
        }
        Ok(id)
    }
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
        self.previews.clear();
        self.registry.invalidate(id);
        Ok(())
    }
    pub(crate) fn revoke(&mut self, id: &str) -> Result<()> {
        self.registry.invalidate(id);
        self.previews.clear();
        self.sources
            .revoke(&self.root.join("upstreams.json"), &self.vault, id)?;
        for (key, receipt) in &self.targets {
            if receipt.selection.upstream_id == id {
                self.problems.insert(key.clone(), "密钥已撤销".into());
            }
        }
        Ok(())
    }
    pub(crate) fn discovery(&self, id: &str) -> Result<(Upstream, HeaderMap)> {
        self.sources
            .check_current(&self.root.join("upstreams.json"))?;
        let source = self.sources.get(id)?;
        Ok((source.clone(), source.headers(&self.vault)?))
    }
    pub(crate) fn is_current(&self, source: &Upstream) -> bool {
        self.sources.get(&source.id) == Ok(source)
    }

    fn selection(&self, request: &Request) -> Result<Selection> {
        let catalog = self.catalog()?;
        if request.revision != catalog.revision {
            return Err("候选有变更，请先刷新".into());
        }
        let mut choice = Selection {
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
            .filter(|r| r.selection.upstream_id == choice.upstream_id)
        {
            choice.models.clone_from(&previous.selection.models);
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
        choice.validate()?;
        Ok(choice)
    }

    fn target_path(&self, id: &str) -> PathBuf {
        self.root.join("targets").join(format!("{id}.json"))
    }
    fn journal(&self, id: &str) -> PathBuf {
        self.root.join("pending").join(format!("{id}.json"))
    }
    fn docs(&self, selection: &Selection, release: bool) -> Result<(Vec<Document>, bool)> {
        let id = selection.id();
        let mut docs = selection.documents(&self.home, false)?;
        let mut conflict = false;
        if let Some(r) = self.targets.get(&id) {
            for owned in &r.files {
                let doc = docs
                    .iter_mut()
                    .find(|d| d.path == owned.path)
                    .ok_or("配置路径已发生变化，需先恢复原目标")?;
                conflict |= doc.restore(owned, &self.vault)?;
            }
        }
        if conflict && !release {
            return Err("所管理的字段已被外部修改，已保留外部值。请先解除接入".into());
        }
        Ok((docs, conflict))
    }
    fn render(&self, s: &Selection, token: &str) -> Result<Vec<Document>> {
        let (mut docs, _) = self.docs(s, false)?;
        let endpoint = self.endpoint.as_ref().ok_or("本地通道尚未启动")?;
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
        let source = self.sources.get(&selection.upstream_id)?.clone();
        if source.credential_version.is_none() {
            return Err("请先在上游中保存该目标的密钥，或选择仅导出".into());
        }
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
        let mut routes = vec![];
        for m in &selection.models {
            let api = m.api_format.ok_or("未选择协议")?;
            if m.advertised_formats.is_empty() {
                warnings.push(format!(
                    "{} 的上游可用性尚未验证，请核对端点后勾选",
                    m.raw_model_id
                ));
            } else if !m
                .advertised_formats
                .iter()
                .any(|a| ApiFormat::parse(a) == Ok(api))
            {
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
        for row in &selection.models {
            match old.iter().find(|old| old.candidate_id == row.candidate_id) {
                Some(original) if original == row => retained.push(&row.raw_model_id),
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
            || !self.is_current(&preview.source)
            || self.targets.get(&id).map(|r| &r.version) != preview.previous.as_ref()
        {
            return Err("候选、凭据或已应用版本发生变化，请重新预览".into());
        }
        self.install(preview.selection, Some(&preview.revisions))?;
        Ok(id)
    }
}

mod lifecycle;

#[cfg(test)]
impl Manager {
    pub(crate) fn point_to_fixture(
        &mut self,
        addr: std::net::SocketAddr,
        private: bool,
    ) -> Result<()> {
        self.sources.point_to_fixture(addr, &self.vault, private)?;
        super::save_json(&self.root.join("upstreams.json"), &self.sources)
    }
}
