//! When a candidate deletion redirects references, publish the preferences,
//! model lists, receipts and catalog in one existing file transaction. No live
//! binding or recovery credential is retired until publication succeeds.
use super::{Agent, Change, Document, FileRevisions, Manager, PathBuf, Receipt, Result, STALE};
use crate::routing::{
    Candidate,
    application::native_locks,
    candidates::Catalog,
    read_json,
    registry::Binding,
    transaction::{self, Plan, read_current},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

const JOURNAL: &str = "reference-edits.json";

#[derive(Default)]
pub(in crate::routing::application) struct StagedEdits {
    clients: BTreeMap<PathBuf, Plan>,
    locks: BTreeMap<Agent, BTreeSet<PathBuf>>,
    receipts: BTreeMap<String, Receipt>,
    records: Vec<Plan>,
    bindings: BTreeMap<String, Binding>,
}

impl StagedEdits {
    pub(in crate::routing::application) fn contains_target(&self, id: &str) -> bool {
        self.receipts.contains_key(id)
    }

    pub(in crate::routing::application) fn target(
        &mut self,
        id: String,
        receipt: Receipt,
        plan: Plan,
    ) {
        self.receipts.insert(id, receipt);
        self.records.push(plan);
    }

    pub(in crate::routing::application) fn binding(
        &mut self,
        id: String,
        binding: Option<Binding>,
    ) {
        if let Some(binding) = binding {
            self.bindings.insert(id, binding);
        }
    }

    pub(in crate::routing::application) fn overlay(&self, docs: &mut [Document]) -> Result<()> {
        for doc in docs {
            if let Some(plan) = self.clients.get(&doc.path) {
                doc.use_staged(plan.after.clone())?;
            }
        }
        Ok(())
    }

    pub(in crate::routing::application) fn add(
        &mut self,
        agent: Agent,
        plans: Vec<Plan>,
    ) -> Result<()> {
        for plan in plans {
            if !plan.is_noop() {
                self.locks
                    .entry(agent)
                    .or_default()
                    .insert(plan.path.clone());
            }
            if let Some(previous) = self.clients.get_mut(&plan.path) {
                if previous.after != plan.before {
                    return Err(STALE.into());
                }
                previous.after = plan.after;
            } else {
                self.clients.insert(plan.path.clone(), plan);
            }
        }
        Ok(())
    }

    fn publish(&mut self, manager: &Manager, catalog: &Catalog) -> Result<()> {
        let _locks = self
            .locks
            .iter()
            .map(|(&agent, paths)| native_locks::acquire(agent, paths.iter()))
            .collect::<Result<Vec<_>>>()?;
        let mut plans: Vec<_> = std::mem::take(&mut self.clients).into_values().collect();
        plans.append(&mut self.records);
        let path = manager.root.join("candidates.json");
        let before = read_current(&path)?.ok_or(STALE)?;
        if &serde_json::from_slice::<Catalog>(&before).map_err(|_| STALE)? != manager.catalog()? {
            return Err(STALE.into());
        }
        let after = serde_json::to_vec_pretty(catalog).map_err(|e| e.to_string())?;
        plans.push(Plan::new(path, Some(before), Some(after)));
        transaction::commit(&manager.root.join(JOURNAL), &plans)
    }
}

impl Manager {
    pub(super) fn commit_reference_edits(
        &mut self,
        changes: Vec<Change>,
        kept: Vec<Candidate>,
    ) -> Result<()> {
        let journal = self.root.join(JOURNAL);
        if journal.exists() {
            return Err("上次修改尚未恢复，请先处理配置冲突。".into());
        }
        let mut next = self.catalog()?.clone();
        next.models = kept;
        next.revision = next.revision.checked_add(1).ok_or("版本超限")?;
        self.staged_edits = Some(StagedEdits::default());
        let mut written = FileRevisions::new();
        let prepare = changes
            .into_iter()
            .try_for_each(|mut change| -> Result<()> {
                for (path, revision) in &mut change.revisions {
                    if let Some(own) = written.get(path) {
                        revision.clone_from(own);
                    }
                }
                written.extend(self.commit_model_removal(&change)?);
                Ok(())
            });
        let mut stage = self.staged_edits.take().ok_or(STALE)?;
        if let Err(error) = prepare.and_then(|()| stage.publish(self, &next)) {
            if journal.exists() {
                for id in stage.receipts.keys() {
                    self.registry.publish(id, None);
                }
                self.problems.insert("references".into(), error.clone());
            } else {
                for file in stage.receipts.values().flat_map(|r| &r.files) {
                    file.cleanup(&self.vault);
                }
            }
            return Err(error);
        }
        for (id, receipt) in stage.receipts {
            if let Some(old) = self.targets.remove(&id) {
                for file in old.files {
                    file.cleanup(&self.vault);
                }
            }
            if receipt.files.is_empty() {
                let _ = fs::remove_file(self.target_path(&id));
            } else {
                self.targets.insert(id.clone(), receipt);
            }
            self.problems.remove(&id);
            self.registry.publish(&id, stage.bindings.remove(&id));
        }
        self.set_catalog(Ok(next))
    }

    pub(in crate::routing::application) fn recover_reference_edits(&self) -> Result<()> {
        let journal = self.root.join(JOURNAL);
        if !journal.exists() {
            return Ok(());
        }
        let mut allowed = vec![self.root.join("candidates.json")];
        for agent in Agent::ALL {
            if let Ok(files) = agent.native_files(&self.home) {
                allowed.extend(files.into_iter().map(|(p, _)| p));
            }
        }
        // Only existing receipts can participate. Their target IDs and file
        // scopes are unchanged, including a release marker with no bindings.
        if let Ok(entries) = fs::read_dir(self.root.join("targets")) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext == "json")
                    && let Ok(Some(receipt)) = read_json::<Receipt>(&path)
                    && receipt.schema_version == 1
                    && path == self.target_path(&receipt.selection.id())
                {
                    allowed.push(path);
                    allowed.extend(
                        receipt
                            .selection
                            .files(&self.home)?
                            .into_iter()
                            .map(|(p, _)| p),
                    );
                }
            }
        }
        transaction::recover(&journal, &allowed)
    }
}
