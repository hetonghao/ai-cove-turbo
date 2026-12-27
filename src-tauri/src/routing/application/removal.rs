//! One outstanding confirmation per manager. Store only identifiers and
//! revisions, never client files, credentials or UI-supplied file paths.
use super::{
    Agent, BTreeMap, Document, Manager, PRESET, PathBuf, Receipt, Result, Selection, Serialize,
    random_id,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemovalPreview {
    pub ticket: String,
    files: Vec<PathBuf>,
    release: bool,
    entries: usize,
}

pub(super) struct PendingRemoval {
    ticket: String,
    agent: Agent,
    model: String,
    target_id: Option<String>,
    previous: Option<String>,
    revisions: BTreeMap<PathBuf, Option<String>>,
}

const STALE: &str = "预览后配置已变化，请重新预览。";

impl Manager {
    pub(crate) fn preview_model_removal(
        &mut self,
        agent: Agent,
        model: &str,
        target_id: Option<&str>,
    ) -> Result<RemovalPreview> {
        self.removal = None;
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
            let next = self.without_model(saved, model)?;
            let release = next.models.is_empty();
            let docs = if release {
                self.docs(&saved.selection, false)?.0
            } else {
                self.render(&next, "TURBO_LOCAL_PLACEHOLDER")?
            };
            (docs, 1, release)
        } else {
            let (docs, entries) = self.remove_from_client(agent, model, prior)?;
            (docs, entries, false)
        };
        let mut files = Vec::new();
        let mut revisions = BTreeMap::new();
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
        let ticket = random_id()?;
        self.removal = Some(PendingRemoval {
            ticket: ticket.clone(),
            agent,
            model: model.to_owned(),
            target_id: target_id.map(str::to_owned),
            previous: prior.map(|r| r.version.clone()),
            revisions,
        });
        Ok(RemovalPreview {
            ticket,
            files,
            release,
            entries,
        })
    }

    fn without_model(&self, saved: &Receipt, model: &str) -> Result<Selection> {
        let mut next = saved.selection.clone();
        next.guard_model_removal(&next.documents(&self.home, false)?, model)?;
        next.models.retain(|m| m.raw_model_id != model);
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

    fn remove_from_client(
        &self,
        agent: Agent,
        model: &str,
        prior: Option<&Receipt>,
    ) -> Result<(Vec<Document>, usize)> {
        let local = self.endpoint.as_deref().ok_or("本机通道尚未启动")?;
        let mut docs = if let Some(r) = prior {
            if !r.selection.native
                || r.files.is_empty()
                || self.registry.find(&r.selection.id()).is_none()
            {
                return Err("接入状态已变化，请先处理接入问题并重新检测。".into());
            }
            self.docs(&r.selection, false)?.0
        } else {
            agent.native_documents(&self.home, false)?
        };
        let info = agent.inspect_documents(&docs, local, false);
        if agent == Agent::Agy && prior.is_none() && !info.managed_gateway() {
            return Err("Antigravity 原生直连时由客户端管理模型。".into());
        }
        // A manual assignment can temporarily mask a client's original default
        // or role. It must still resolve after the assignment is detached.
        for manual in self
            .targets
            .values()
            .filter(|r| r.selection.agent == agent && !r.selection.native && !r.files.is_empty())
        {
            let (restored, _) = self.docs(&manual.selection, false)?;
            info.guard_client_references(&restored, model)?;
        }
        let entries = info.remove_client_model(agent, &mut docs, model)?;
        let after = agent.inspect_documents(&docs, local, false);
        if after
            .providers
            .iter()
            .any(|p| p.route.is_some() && p.models.iter().any(|name| name == model))
        {
            return Err("仍有配置引用这个模型，请先在客户端更换引用。".into());
        }
        Ok((docs, entries))
    }

    pub(crate) fn apply_model_removal(&mut self, ticket: &str) -> Result<Agent> {
        let plan = self
            .removal
            .take()
            .filter(|p| p.ticket == ticket)
            .ok_or(STALE)?;
        self.commit_model_removal(&plan)?;
        Ok(plan.agent)
    }

    fn commit_model_removal(&mut self, plan: &PendingRemoval) -> Result<()> {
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
            let next = self.without_model(&saved, &plan.model)?;
            if !next.models.is_empty() {
                return self.install(next, Some(&plan.revisions));
            }
            let (docs, _) = self.docs(&saved.selection, false)?;
            verify(&docs)?;
            return self.commit_detach(saved, docs, false, false);
        }
        let (mut docs, _) = self.remove_from_client(agent, &plan.model, saved.as_ref())?;
        verify(&docs)?;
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
