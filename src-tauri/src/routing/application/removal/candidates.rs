//! A candidate is independent of its applied copies. A confirmation can remove
//! copies from a subset of the previewed clients, never from a new client.
use super::references::Reference;
use super::{
    Agent, BTreeSet, Change, FileRevisions, Manager, PRESET, PathBuf, PendingRemoval, Receipt,
    Result, STALE, Serialize, random_id,
};
use crate::routing::{digest, read_json, transaction::read_current};
use std::collections::BTreeMap;

#[derive(Serialize)]
pub(crate) struct CandidateRemovalPreview {
    pub ticket: String,
    agents: BTreeMap<Agent, AgentPreview>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentPreview {
    models: BTreeSet<String>,
    references: Vec<Reference>,
    blocked: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    issue: Option<String>,
    files: BTreeSet<PathBuf>,
    client: bool,
    release: bool,
}

impl Manager {
    fn related_sources(
        &self,
        agent: Agent,
        selected: &BTreeSet<&str>,
    ) -> Vec<(Option<String>, Vec<String>)> {
        let mut sources = Vec::new();
        for (id, receipt) in &self.targets {
            let selection = &receipt.selection;
            if selection.agent != agent
                || selection.native
                || selection.upstream_id != PRESET
                || receipt.files.is_empty()
            {
                continue;
            }
            let models: Vec<_> = selection
                .models
                .iter()
                .filter(|m| selected.contains(m.raw_model_id.as_str()))
                .map(|m| m.raw_model_id.clone())
                .collect();
            if !models.is_empty() {
                sources.push((Some(id.clone()), models));
            }
        }
        // Exclusive apps expose the assignment itself at their native path.
        if self
            .targets
            .get(&agent.native_id())
            .is_some_and(|r| !r.selection.native)
        {
            return sources;
        }
        let local = self.endpoint.as_deref().unwrap_or("http://127.0.0.1:44175");
        if let Ok(info) = agent.inspection(&self.home, local, false)
            && (agent != Agent::Agy || info.managed_gateway())
        {
            let models: BTreeSet<_> = info
                .providers
                .iter()
                .flat_map(|p| &p.models)
                .chain(&info.default_model)
                .filter(|model| selected.contains(model.as_str()))
                .cloned()
                .collect();
            if !models.is_empty() {
                sources.push((None, models.into_iter().collect()));
            }
        }
        sources
    }

    fn candidate_changes(
        &self,
        agent: Agent,
        selected: &BTreeSet<&str>,
        replacements: &BTreeMap<String, String>,
    ) -> Result<(AgentPreview, Vec<Change>)> {
        let mut summary = AgentPreview::default();
        let mut proposed = Vec::new();
        for (target, mut models) in self.related_sources(agent, selected) {
            let references = self.removal_references(agent, target.as_deref(), selected)?;
            let (edits, protected) = Reference::selected(&references, replacements)?;
            summary.references.extend(references);
            for model in protected {
                summary.blocked.insert(
                    model,
                    "默认模型或角色仍在使用这个模型，请先更换所有引用。".into(),
                );
            }
            models.retain(|id| !summary.blocked.contains_key(id));
            if models.is_empty() {
                continue;
            }
            let plan = self.plan_removal(agent, &models, target.as_deref(), &edits);
            if let Err(reason) = &plan {
                // A default or role protects that model across all sources of
                // this client. Keep unrelated rows in the same batch selectable.
                for model in &models {
                    let error = if models.len() == 1 {
                        Some(reason.clone())
                    } else {
                        self.plan_removal(
                            agent,
                            std::slice::from_ref(model),
                            target.as_deref(),
                            &edits,
                        )
                        .err()
                    };
                    if let Some(error) = error {
                        summary.blocked.insert(model.clone(), error);
                    }
                }
            }
            proposed.push((target, models, plan, edits));
        }

        let mut changes = Vec::new();
        for (target, mut models, plan, edits) in proposed {
            let count = models.len();
            models.retain(|id| !summary.blocked.contains_key(id));
            if models.is_empty() {
                continue;
            }
            let change = if models.len() == count {
                plan?
            } else {
                self.plan_removal(agent, &models, target.as_deref(), &edits)?
            };
            summary.client |= target.is_none();
            summary.release |= change.release;
            summary.models.extend(models);
            summary.files.extend(change.files.iter().cloned());
            changes.push(change);
        }
        Ok((summary, changes))
    }

    pub(crate) fn preview_candidate_removal(
        &mut self,
        revision: u64,
        ids: BTreeSet<String>,
    ) -> Result<CandidateRemovalPreview> {
        self.preview_replacing_candidates(revision, ids, &BTreeMap::new())
    }

    pub(crate) fn preview_replacing_candidates(
        &mut self,
        revision: u64,
        ids: BTreeSet<String>,
        replacements: &BTreeMap<String, String>,
    ) -> Result<CandidateRemovalPreview> {
        self.removal = None;
        if let Some(problem) = self.problems.get("references") {
            return Err(problem.clone());
        }
        let catalog = self.catalog()?;
        catalog.check_current(&self.root.join("candidates.json"))?;
        let selected: BTreeSet<_> = catalog
            .models
            .iter()
            .filter(|m| m.upstream_id == PRESET && ids.contains(&m.candidate_id))
            .map(|m| m.raw_model_id.as_str())
            .collect();
        if revision != catalog.revision || ids.is_empty() || ids.len() != selected.len() {
            return Err(STALE.into());
        }
        let ticket = random_id()?;
        let mut agents = BTreeMap::new();
        let mut changes = Vec::new();
        for agent in Agent::ALL.into_iter().filter(|a| a.available_in_release()) {
            match self.candidate_changes(agent, &selected, replacements) {
                Ok((preview, plans)) => {
                    if !preview.models.is_empty() || !preview.blocked.is_empty() {
                        agents.insert(agent, preview);
                        changes.extend(plans);
                    }
                }
                // Individually safe edits can conflict in combination. Do not
                // issue a write plan for this client, even for its other sources.
                Err(reason) => {
                    agents.insert(
                        agent,
                        AgentPreview {
                            issue: Some(reason),
                            ..AgentPreview::default()
                        },
                    );
                }
            }
        }
        if replacements.keys().any(|key| {
            !agents
                .values()
                .flat_map(|a| &a.references)
                .any(|r| &r.key == key)
        }) {
            return Err(STALE.into());
        }
        self.removal = Some(PendingRemoval::Candidates {
            ticket: ticket.clone(),
            revision,
            ids,
            changes,
        });
        Ok(CandidateRemovalPreview { ticket, agents })
    }

    fn check_change(&self, change: &Change) -> Result<()> {
        let id = change
            .target_id
            .clone()
            .unwrap_or_else(|| change.agent.native_id());
        if self.journal(&id).exists()
            || self.targets.get(&id).map(|r| &r.version) != change.previous.as_ref()
            || read_json::<Receipt>(&self.target_path(&id))?.map(|r| r.version) != change.previous
        {
            return Err(STALE.into());
        }
        for (path, expected) in &change.revisions {
            if read_current(path)?.as_deref().map(digest) != *expected {
                return Err(STALE.into());
            }
        }
        Ok(())
    }

    pub(crate) fn apply_candidate_removal(
        &mut self,
        ticket: &str,
        agents: &BTreeSet<Agent>,
        mut on_change: impl FnMut(&Self, Agent),
    ) -> Result<()> {
        let Some(PendingRemoval::Candidates {
            ticket: pending,
            revision,
            ids,
            mut changes,
        }) = self.removal.take()
        else {
            return Err(STALE.into());
        };
        let catalog = self.catalog()?;
        catalog.check_current(&self.root.join("candidates.json"))?;
        if pending != ticket
            || revision != catalog.revision
            || agents
                .iter()
                .any(|agent| !changes.iter().any(|c| c.agent == *agent))
        {
            return Err(STALE.into());
        }
        let kept = catalog
            .models
            .iter()
            .filter(|m| !ids.contains(&m.candidate_id))
            .cloned()
            .collect();
        changes.retain(|c| agents.contains(&c.agent));
        // Check all selected files before the first write. Each individual
        // transaction still checks its own revisions at publication time.
        if !changes.is_empty() {
            self.sources
                .check_current(&self.root.join("upstreams.json"))?;
            for change in &changes {
                self.check_change(change)?;
            }
        }
        if changes.iter().any(|c| !c.edits.is_empty()) {
            self.commit_reference_edits(changes, kept)?;
            for &agent in agents {
                on_change(self, agent);
            }
            return Ok(());
        }
        let mut written = FileRevisions::new();
        let mut updated = BTreeSet::new();
        let result = (|| {
            for mut change in changes {
                for (path, revision) in &mut change.revisions {
                    if let Some(own) = written.get(path) {
                        revision.clone_from(own);
                    }
                }
                written.extend(
                    self.commit_model_removal(&change)
                        .map_err(|e| format!("{} 同步失败。{e}", change.agent.name()))?,
                );
                updated.insert(change.agent.name());
                on_change(self, change.agent);
            }
            self.save_candidates(revision, kept)
        })();
        result.map_err(|error| {
            if updated.is_empty() {
                error
            } else {
                let names = updated.into_iter().collect::<Vec<_>>().join("、");
                format!("候选未删除。{names} 已有配置更新，请核对后重试。{error}")
            }
        })
    }
}
