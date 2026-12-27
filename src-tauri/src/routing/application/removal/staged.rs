//! When a candidate deletion redirects references, publish the preferences,
//! model lists, receipts and catalog in one existing file transaction. No live
//! binding or recovery credential is retired until publication succeeds.
use super::{Agent, Change, Document, FileRevisions, Manager, PathBuf, Receipt, Result, STALE};
use crate::routing::{
    Candidate,
    application::native_locks,
    candidates::Catalog,
    document::Ownership,
    read_json,
    registry::Binding,
    save_json,
    transaction::{self, Plan, read_current},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

const JOURNAL: &str = "reference-edits.json";
const BACKUPS: &str = "reference-backups.json";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::{save_json, upstreams::random_id};

    #[test]
    fn recovery_retires_only_unreferenced_backup_ids() -> Result<()> {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let manager = Manager::new(tmp.path().into(), &tmp.path().join("data"));
        let old = format!("previous-{}", random_id()?);
        let active = format!("previous-{}", random_id()?);
        let unrelated = random_id()?;
        for id in [&old, &active, &unrelated] {
            manager.vault.set(id, "mock-credential")?;
        }
        let note = manager.root.join("reference-backups.json");
        save_json(&note, &[&old, &active, &unrelated])?;
        let selection = super::super::Selection::native(Agent::Pi);
        let receipt = serde_json::json!({"schemaVersion":1,"credentialVersion":"fixture","selection":selection,
            "version":"test","files":[{"path":tmp.path().join(".pi/agent/models.json"),"kind":"Jsonc","existed":true,
                "fields":[{"path":["apiKey"],"before":{"Protected":active},"written":"test"}],"parents":[]}],"resume":true,"restored":{}});
        save_json(&manager.target_path(&selection.id()), &receipt)?;
        manager.recover_reference_edits()?;
        assert!(!note.exists());
        assert!(manager.vault.get(&old).is_err());
        assert!(manager.vault.get(&active).is_ok());
        assert!(manager.vault.get(&unrelated).is_ok());
        Ok(())
    }
}

#[derive(Default)]
pub(in crate::routing::application) struct StagedEdits {
    clients: BTreeMap<PathBuf, Plan>,
    locks: BTreeMap<Agent, BTreeSet<PathBuf>>,
    receipts: BTreeMap<String, Receipt>,
    records: Vec<Plan>,
    bindings: BTreeMap<String, Binding>,
    backups: BTreeMap<String, zeroize::Zeroizing<String>>,
}

impl StagedEdits {
    pub(in crate::routing::application) fn backup(&mut self, id: &str, value: &serde_json::Value) {
        self.backups
            .insert(id.into(), zeroize::Zeroizing::new(value.to_string()));
    }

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
        // Record only opaque IDs before touching the system vault. Recovery
        // can then determine which side of the transaction owns each backup.
        let note = manager.root.join(BACKUPS);
        let mut ids = read_json::<BTreeSet<String>>(&note)?.unwrap_or_default();
        ids.extend(self.backups.keys().cloned());
        ids.extend(
            self.receipts
                .keys()
                .filter_map(|id| manager.targets.get(id))
                .flat_map(|r| &r.files)
                .flat_map(Ownership::backup_ids)
                .cloned(),
        );
        if !ids.is_empty() {
            save_json(&note, &ids)?;
        }
        for (id, value) in &self.backups {
            manager.vault.set(id, value)?;
        }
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
                self.pause_reference_edits(&error);
            } else {
                let _ = self.retire_reference_backups();
            }
            return Err(error);
        }
        for (id, receipt) in stage.receipts {
            self.targets.remove(&id);
            if receipt.files.is_empty() {
                let _ = fs::remove_file(self.target_path(&id));
            } else {
                self.targets.insert(id.clone(), receipt);
            }
            self.problems.remove(&id);
            self.registry.publish(&id, stage.bindings.remove(&id));
        }
        let _ = self.retire_reference_backups();
        self.set_catalog(Ok(next))
    }

    fn retire_reference_backups(&self) -> Result<()> {
        let note = self.root.join(BACKUPS);
        let Some(mut ids) = read_json::<BTreeSet<String>>(&note)? else {
            return Ok(());
        };
        for folder in ["targets", "intent"] {
            let dir = self.root.join(folder);
            if !dir.try_exists().map_err(|e| e.to_string())? {
                continue;
            }
            for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
                let path = entry.map_err(|e| e.to_string())?.path();
                if path.extension().is_some_and(|ext| ext == "json") {
                    let receipt = read_json::<Receipt>(&path)?.ok_or(STALE)?;
                    for id in receipt.files.iter().flat_map(Ownership::backup_ids) {
                        ids.remove(id);
                    }
                }
            }
        }
        for id in ids {
            if id.strip_prefix("previous-").is_some_and(|s| {
                s.len() == 43
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            }) {
                self.vault.remove(&id)?;
            }
        }
        fs::remove_file(note).map_err(|e| e.to_string())
    }

    pub(in crate::routing::application) fn pause_reference_edits(&mut self, error: &str) {
        let pending = transaction::pending_paths(&self.root.join(JOURNAL));
        self.problems.insert(
            "references".into(),
            format!("{error}。处理后请在「管理智能体」中重新检测。"),
        );
        for agent in Agent::ALL {
            let affected = pending.as_ref().map_or(true, |paths| {
                let prefix = format!("{}-", agent.id());
                paths.iter().any(|p| {
                    p.parent() == Some(self.root.join("targets").as_path())
                        && p.file_stem()
                            .and_then(|s| s.to_str())
                            .is_some_and(|id| id.starts_with(&prefix))
                }) || agent
                    .native_files(&self.home)
                    .is_ok_and(|files| files.iter().any(|(p, _)| paths.contains(p)))
            });
            if !affected {
                continue;
            }
            self.waiting_for_recovery.insert(agent);
            for (id, receipt) in &self.targets {
                if receipt.selection.agent == agent {
                    self.registry.publish(id, None);
                }
            }
        }
    }

    pub(in crate::routing::application) fn recover_reference_edits(&self) -> Result<()> {
        let journal = self.root.join(JOURNAL);
        if !journal.exists() {
            let _ = self.retire_reference_backups();
            return Ok(());
        }
        let pending = transaction::pending_paths(&journal)?;
        let mut allowed = vec![self.root.join("candidates.json")];
        let mut locks = Vec::new();
        for agent in Agent::ALL {
            if let Ok(files) = agent.native_files(&self.home) {
                let paths: Vec<_> = files
                    .into_iter()
                    .map(|(p, _)| p)
                    .filter(|p| pending.contains(p))
                    .collect();
                locks.extend(native_locks::acquire(agent, paths.iter())?);
                allowed.extend(paths);
            }
        }
        // Only existing receipts can participate. Their target IDs and file
        // scopes are unchanged, including a release marker with no bindings.
        if let Ok(entries) = fs::read_dir(self.root.join("targets")) {
            for entry in entries.flatten() {
                let path = entry.path();
                if pending.contains(&path)
                    && path.extension().is_some_and(|ext| ext == "json")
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
        transaction::recover(&journal, &allowed)?;
        drop(locks);
        let _ = self.retire_reference_backups();
        Ok(())
    }
}
