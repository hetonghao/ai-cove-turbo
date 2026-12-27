//! One outstanding confirmation per manager. Store only identifiers and
//! revisions, never client files, credentials or UI-supplied file paths.
use super::{
    Agent, Document, FileRevisions, Manager, PRESET, PathBuf, Receipt, Result, Selection,
    Serialize, random_id,
};
use references::Edits;
use std::collections::BTreeSet;

mod candidates;
mod references;
mod staged;
pub(crate) use candidates::CandidateRemovalPreview;
pub(super) use staged::StagedEdits;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemovalPreview {
    pub ticket: String,
    references: Vec<references::Reference>,
    files: Vec<PathBuf>,
    release: bool,
    entries: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DefaultPreview {
    pub ticket: String,
    files: Vec<PathBuf>,
    previous_default: Option<String>,
}

pub(super) enum PendingRemoval {
    Default {
        ticket: String,
        change: Change,
    },
    Model {
        ticket: String,
        change: Change,
    },
    Candidates {
        ticket: String,
        revision: u64,
        ids: BTreeSet<String>,
        changes: Vec<Change>,
    },
}

pub(super) struct Change {
    agent: Agent,
    models: Vec<String>,
    edits: Edits,
    target_id: Option<String>,
    previous: Option<String>,
    revisions: FileRevisions,
    files: Vec<PathBuf>,
    release: bool,
    entries: usize,
}

const STALE: &str = "预览后配置已变化，请重新预览。";

impl Manager {
    pub(crate) fn preview_default_model(
        &mut self,
        agent: Agent,
        model: &str,
        target_id: Option<&str>,
    ) -> Result<DefaultPreview> {
        self.removal = None;
        if !agent.available_in_release() || !agent.allows_default() {
            return Err("请在客户端内更改默认模型。".into());
        }
        let previous_default = if let Some(id) = target_id {
            let selection = &self.targets.get(id).ok_or(STALE)?.selection;
            selection
                .default_id
                .as_ref()
                .map(|key| selection.model(key).map(|m| m.raw_model_id.clone()))
                .transpose()?
        } else {
            agent
                .inspection(&self.home, self.endpoint.as_deref().ok_or(STALE)?, false)?
                .default_model
        };
        if previous_default.as_deref() == Some(model) {
            return Err("已经是默认模型。".into());
        }
        let edits = [(
            "default".into(),
            references::Edit {
                from: None,
                to: model.to_owned(),
            },
        )]
        .into();
        let change = self.plan_removal(agent, &[], target_id, &edits)?;
        let preview = DefaultPreview {
            ticket: random_id()?,
            files: change.files.clone(),
            previous_default,
        };
        self.removal = Some(PendingRemoval::Default {
            ticket: preview.ticket.clone(),
            change,
        });
        Ok(preview)
    }

    pub(crate) fn apply_default_model(&mut self, ticket: &str) -> Result<Agent> {
        let Some(PendingRemoval::Default {
            ticket: pending,
            change,
        }) = self.removal.take()
        else {
            return Err(STALE.into());
        };
        if pending != ticket {
            return Err(STALE.into());
        }
        self.commit_model_removal(&change)?;
        Ok(change.agent)
    }

    #[cfg(test)]
    pub(crate) fn preview_model_removal(
        &mut self,
        agent: Agent,
        model: &str,
        target_id: Option<&str>,
    ) -> Result<RemovalPreview> {
        let preview = self.preview_removing_model(agent, model, target_id, &Default::default())?;
        if preview.ticket.is_empty() {
            return Err("请先更换引用".into());
        }
        Ok(preview)
    }

    pub(crate) fn preview_removing_model(
        &mut self,
        agent: Agent,
        model: &str,
        target_id: Option<&str>,
        replacements: &std::collections::BTreeMap<String, String>,
    ) -> Result<RemovalPreview> {
        self.removal = None;
        let references = self.removal_references(agent, target_id, &[model].into())?;
        let edits = references::Reference::selected(&references, replacements)?;
        if replacements.len() != edits.len() {
            return Err(STALE.into());
        }
        if edits.len() != references.len() {
            return Ok(RemovalPreview {
                ticket: String::new(),
                references,
                files: vec![],
                release: false,
                entries: 0,
            });
        }
        let change = self.plan_removal(agent, &[model.to_owned()], target_id, &edits)?;
        let preview = RemovalPreview {
            ticket: random_id()?,
            references,
            files: change.files.clone(),
            release: change.release,
            entries: change.entries,
        };
        self.removal = Some(PendingRemoval::Model {
            ticket: preview.ticket.clone(),
            change,
        });
        Ok(preview)
    }

    fn plan_removal(
        &self,
        agent: Agent,
        models: &[String],
        target_id: Option<&str>,
        edits: &Edits,
    ) -> Result<Change> {
        let edits = edits
            .iter()
            .filter(|(_, edit)| edit.from.as_ref().is_none_or(|v| models.contains(v)))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<Edits>();
        let id = target_id.map_or_else(|| agent.native_id(), str::to_owned);
        let prior = self.targets.get(&id);
        let (docs, entries, release) = if target_id.is_some() {
            let saved = prior.ok_or(STALE)?;
            if saved.selection.agent != agent
                || saved.selection.native
                || saved.selection.upstream_id != PRESET
                || saved.files.is_empty()
            {
                return Err(STALE.into());
            }
            let next = self.without_models(saved, models, &edits)?;
            let release = next.models.is_empty();
            let docs = if release {
                self.docs(&saved.selection, false)?.0
            } else {
                self.render(&next, "TURBO_LOCAL_PLACEHOLDER")?
            };
            (docs, models.len(), release)
        } else {
            let (docs, entries) = self.remove_from_client(agent, models, prior, &edits)?;
            (docs, entries, false)
        };
        let mut files = Vec::new();
        let mut revisions = FileRevisions::new();
        for doc in docs {
            revisions.insert(doc.path.clone(), doc.revision());
            if !doc.changes().is_empty() {
                doc.render()?;
                files.push(doc.path);
            }
        }
        if files.is_empty() {
            return Err(STALE.into());
        }
        Ok(Change {
            agent,
            models: models.to_vec(),
            edits,
            target_id: target_id.map(str::to_owned),
            previous: prior.map(|r| r.version.clone()),
            revisions,
            files,
            release,
            entries,
        })
    }

    fn without_models(
        &self,
        saved: &Receipt,
        models: &[String],
        edits: &Edits,
    ) -> Result<Selection> {
        let mut next = saved.selection.clone();
        next.redirect_references(edits)?;
        if !models.is_empty() {
            // Check references in the projected client, not the independent
            // default restored later when this assignment is detached.
            let docs = if edits.is_empty() {
                next.documents(&self.home, false)?
            } else {
                let mut remaining = next.clone();
                remaining
                    .models
                    .retain(|m| !models.contains(&m.raw_model_id));
                remaining.update_catalog_options(None)?;
                self.render(&remaining, "TURBO_LOCAL_PLACEHOLDER")?
            };
            for model in models {
                next.guard_model_removal(&docs, model)?;
            }
        }
        next.models.retain(|m| !models.contains(&m.raw_model_id));
        next.update_catalog_options(None)?;
        if !next.models.is_empty() {
            let source = self.sources.effective(PRESET, Some(next.agent))?;
            if source.credential_version.as_ref() != Some(&saved.credential_version) {
                return Err("密钥已更改，请先在「调整分配」中确认新密钥。".into());
            }
            self.check_access(&source)?;
        }
        Ok(next)
    }

    fn redirect_client_fields(
        agent: Agent,
        docs: &mut [Document],
        local: &str,
        edits: &Edits,
    ) -> Result<()> {
        if edits.is_empty() {
            return Ok(());
        }
        let fields = agent
            .inspect_documents(docs, local, false)
            .model_fields(agent, docs);
        for (slot, edit) in edits {
            let field = fields
                .iter()
                .find(|field| &field.name == slot)
                .ok_or(STALE)?;
            if edit.from.is_some() && field.current != edit.from {
                return Err(STALE.into());
            }
            field.write(docs, &edit.to)?;
        }
        Ok(())
    }

    fn remove_from_client(
        &self,
        agent: Agent,
        models: &[String],
        prior: Option<&Receipt>,
        edits: &Edits,
    ) -> Result<(Vec<Document>, usize)> {
        let local = self.endpoint.as_deref().ok_or("本机通道尚未启动")?;
        let mut docs = if let Some(r) = prior {
            if !r.selection.native
                || r.files.is_empty()
                || self.registry.find(&r.selection.id()).is_none()
            {
                return Err("接入状态已变化，请先处理接入问题并重新检测。".into());
            }
            // A preference-only edit uses the live files so it cannot rewrite
            // the client's connection, read its previous key or rotate a token.
            let mut live = agent.native_documents(&self.home, false)?;
            if let Some(stage) = &self.staged_edits {
                stage.overlay(&mut live)?;
            }
            let missing_pi_default = agent == Agent::Pi
                && !edits.is_empty()
                && !agent
                    .inspect_documents(&live, local, false)
                    .providers
                    .iter()
                    .any(|p| p.route.is_some() && p.models.iter().any(|id| models.contains(id)));
            if models.is_empty() || missing_pi_default {
                live
            } else {
                self.docs(&r.selection, false)?.0
            }
        } else {
            let mut docs = agent.native_documents(&self.home, false)?;
            if let Some(stage) = &self.staged_edits {
                stage.overlay(&mut docs)?;
            }
            docs
        };
        let mut info = agent.inspect_documents(&docs, local, false);
        if agent == Agent::Agy && prior.is_none() && !info.managed_gateway() {
            return Err("Antigravity 原生直连时由客户端管理模型。".into());
        }
        if !edits.is_empty() {
            Self::redirect_client_fields(agent, &mut docs, local, edits)?;
            for owner in self
                .targets
                .values()
                .filter(|r| !r.selection.native)
                .flat_map(|r| &r.files)
            {
                if docs
                    .iter()
                    .any(|doc| doc.path == owner.path && owner.keys().any(|key| doc.owns(key)))
                {
                    return Err("该默认项或角色由手动分配管理，请先在「调整」中恢复原设置。".into());
                }
            }
            info = agent.inspect_documents(&docs, local, false);
        }
        if models.is_empty() {
            return Ok((docs, 0));
        }
        // A manual assignment can temporarily mask a client's original default
        // or role. It must still resolve after the assignment is detached.
        for manual in self
            .targets
            .values()
            .filter(|r| r.selection.agent == agent && !r.selection.native && !r.files.is_empty())
        {
            let (mut restored, _) = self.docs(&manual.selection, false)?;
            // The explicit reference change is part of the new baseline. Check
            // the restored view with that change, never a hidden old default.
            Self::redirect_client_fields(agent, &mut restored, local, edits)?;
            for model in models {
                info.guard_client_references(&restored, model)?;
            }
        }
        let mut entries = 0;
        for model in models {
            // A dangling default (e.g. Pi) can be the only trace of a model.
            if edits.values().any(|e| e.from.as_ref() == Some(model))
                && !info
                    .providers
                    .iter()
                    .any(|p| p.route.is_some() && p.models.contains(model))
                && info.default_model.as_ref() != Some(model)
            {
                continue;
            }
            entries += info.remove_client_model(agent, &mut docs, model)?;
        }
        let after = agent.inspect_documents(&docs, local, false);
        if after
            .providers
            .iter()
            .any(|p| p.route.is_some() && p.models.iter().any(|name| models.contains(name)))
        {
            return Err("仍有配置引用这个模型，请先在客户端更换引用。".into());
        }
        Ok((docs, entries))
    }

    pub(crate) fn apply_model_removal(&mut self, ticket: &str) -> Result<Agent> {
        let Some(PendingRemoval::Model {
            ticket: pending,
            change,
        }) = self.removal.take()
        else {
            return Err(STALE.into());
        };
        if ticket != pending {
            return Err(STALE.into());
        }
        self.commit_model_removal(&change)?;
        Ok(change.agent)
    }

    fn commit_model_removal(&mut self, plan: &Change) -> Result<FileRevisions> {
        let agent = plan.agent;
        let id = plan
            .target_id
            .as_ref()
            .map_or_else(|| agent.native_id(), Clone::clone);
        let saved = self.targets.get(&id).cloned();
        if saved.as_ref().map(|r| &r.version) != plan.previous.as_ref()
            || self.journal(&id).exists()
        {
            return Err(STALE.into());
        }
        let verify = |docs: &[Document]| -> Result<()> {
            if docs.len() != plan.revisions.len()
                || docs
                    .iter()
                    .any(|d| plan.revisions.get(&d.path) != Some(&d.revision()))
            {
                return Err(STALE.into());
            }
            Ok(())
        };
        self.previews.retain(|_, p| p.selection.agent != agent);
        if plan.target_id.is_some() {
            let saved = saved.ok_or(STALE)?;
            let next = self.without_models(&saved, &plan.models, &plan.edits)?;
            if !next.models.is_empty() {
                return self.install(next, Some(&plan.revisions));
            }
            let (docs, _) = self.docs(&saved.selection, false)?;
            verify(&docs)?;
            return self.commit_detach(saved, docs, false, false);
        }
        let (mut docs, _) =
            self.remove_from_client(agent, &plan.models, saved.as_ref(), &plan.edits)?;
        verify(&docs)?;
        if plan.models.is_empty() || (agent == Agent::Pi && plan.entries == 0) {
            return self.commit_client_edits(agent, docs);
        }
        let Some(saved) = saved else {
            return self.commit_client_edits(agent, docs);
        };
        for doc in &mut docs {
            doc.keep_client_edits();
        }
        let info = agent.inspect_documents(&docs, self.endpoint.as_deref().ok_or(STALE)?, false);
        if info.links.is_empty() {
            return self.commit_detach(saved, docs, false, false);
        }
        self.sources
            .check_current(&self.root.join("upstreams.json"))?;
        let replace = !saved.credential_version.is_empty();
        if replace
            && self
                .sources
                .effective(PRESET, Some(agent))?
                .credential_version
                .as_ref()
                != Some(&saved.credential_version)
        {
            return Err(STALE.into());
        }
        self.install_native(agent, docs, info, replace)
    }
}
