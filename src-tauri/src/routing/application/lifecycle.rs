//! Commit or restore a single target. Publish the binding only after client files
//! and the matching receipt have all been committed and read back.
use super::{Binding, FileRevisions, Manager, Ownership, Receipt, Result, Selection, random_id};
use crate::routing::{
    LOCAL_PREFIX,
    document::Document,
    read_json, save_json,
    transaction::{self, Plan, read_current},
};
use std::{collections::BTreeMap, fs, path::PathBuf};

// Two assignments can share a config file. During a confirmed batch, advance
// its expected revision only to the exact bytes committed by the previous step.
pub(super) fn written_revisions(plans: &[Plan]) -> FileRevisions {
    plans
        .iter()
        .filter(|p| !p.is_noop())
        .map(|p| {
            (
                p.path.clone(),
                p.after.as_deref().map(crate::routing::digest),
            )
        })
        .collect()
}

#[derive(Default)]
pub(super) struct LocalToken {
    pub(super) value: String,
    #[cfg(any(test, target_os = "macos", windows))]
    sealed: Option<crate::routing::upstreams::SealedToken>,
}

impl Manager {
    fn check_restored_fields(&self, saved: &Receipt, docs: &[Document]) -> Result<()> {
        for doc in docs {
            let fields = saved
                .restored
                .get(&doc.path)
                .ok_or("配置位置已变更，请重新预览")?;
            for (key, expected) in fields {
                if doc.matches_field(key, expected) {
                    continue;
                }
                // Old Windows receipts fingerprinted the fixed path before the
                // legacy catalog returned its original pointer on shutdown.
                if key.as_slice() == ["model_catalog_json"]
                    && let [cfg, _] = docs
                    && cfg.path == doc.path
                    && let Some(released) = self.released_codex_catalog(&saved.selection, docs)
                    && crate::routing::document::matches_hash(
                        Some(&serde_json::json!(released.fixed_path)),
                        expected,
                    )
                {
                    continue;
                }
                return Err("退出后配置已变化，保留外部修改，请重新预览".into());
            }
        }
        Ok(())
    }

    pub(super) fn local_token(
        &self,
        selection: &Selection,
        credential_version: &str,
        docs: &[Document],
    ) -> Result<LocalToken> {
        #[cfg(not(any(test, target_os = "macos", windows)))]
        let _ = (selection, docs);
        if credential_version.is_empty() {
            return Ok(LocalToken::default());
        }
        #[cfg(any(test, target_os = "macos", windows))]
        if selection.agent == super::Agent::Codex {
            let id = selection.id();
            // Native models describe the client's current choices. Only an explicit
            // assignment uses that list to restrict the binding's permissions.
            let saved = self.targets.get(&id).filter(|r| {
                r.resume
                    && r.files.is_empty()
                    && (r.selection == *selection
                        || (r.selection.native
                            && selection.native
                            && r.selection.agent == selection.agent
                            && r.selection.upstream_id == selection.upstream_id
                            && r.selection.websockets == selection.websockets))
                    && r.credential_version == credential_version
                    && r.codex_token.is_some()
            });
            let previous = if let Some(r) = saved
                && r.restored.len() == docs.len()
                && self.check_restored_fields(r, docs).is_ok()
            {
                r.codex_token.as_ref()
            } else {
                None
            };
            let context = format!("codex-local/{id}/{}/{credential_version}", selection.native);
            let (value, sealed) = self.vault.codex_token(&context, previous)?;
            return Ok(LocalToken {
                value,
                sealed: Some(sealed),
            });
        }
        Ok(LocalToken {
            value: format!("{LOCAL_PREFIX}{}", random_id()?),
            #[cfg(any(test, target_os = "macos", windows))]
            sealed: None,
        })
    }

    pub(crate) fn prepare_credentials(&self, interactive: bool) -> Result<()> {
        #[cfg(not(any(test, target_os = "macos")))]
        let _ = interactive;
        #[cfg(any(test, target_os = "macos"))]
        {
            let mut ids = self.sources.saved_ids();
            // Recovery can refer to both the last committed and an interrupted receipt.
            for folder in ["targets", "intent"] {
                let dir = self.root.join(folder);
                transaction::guard_path(&dir)?;
                let Ok(files) = fs::read_dir(&dir) else {
                    continue;
                };
                for entry in files.flatten() {
                    let path = entry.path();
                    if path.extension().is_some_and(|ext| ext == "json")
                        && let Ok(Some(receipt)) = read_json::<Receipt>(&path)
                        && receipt.schema_version == 1
                        && path.file_stem().and_then(|s| s.to_str())
                            == Some(receipt.selection.id().as_str())
                    {
                        ids.extend(
                            receipt
                                .files
                                .iter()
                                .flat_map(Ownership::backup_ids)
                                .cloned(),
                        );
                    }
                }
            }
            self.vault.prepare(&ids, interactive)?;
        }
        Ok(())
    }

    pub(crate) fn unlock_credentials(&mut self) -> Result<bool> {
        // Retrying after a file error must not unexpectedly open Keychain UI.
        self.prepare_credentials(self.vault_issue() == Some("migration"))?;
        if self.vault_issue() == Some("migration") {
            return Ok(false);
        }
        self.retry_locked_bindings(None)?;
        Ok(true)
    }

    pub(super) fn retry_locked_bindings(&mut self, agent: Option<super::Agent>) -> Result<()> {
        self.sources
            .check_current(&self.root.join("upstreams.json"))?;
        for (id, receipt) in &self.targets {
            if agent.is_none_or(|app| app == receipt.selection.agent)
                && self.registry.locked(id)
                && receipt.resume
                && !receipt.files.is_empty()
                && read_json::<Receipt>(&self.target_path(id))?
                    .is_some_and(|r| r.version == receipt.version)
                && receipt.files.iter().all(Ownership::matches_disk)
                && self.registry.reactivate(id, &receipt.version)
            {
                self.problems.remove(id);
            }
        }
        Ok(())
    }

    fn intent(&self, id: &str) -> PathBuf {
        self.root.join("intent").join(format!("{id}.json"))
    }
    fn write_target(&mut self, receipt: Receipt, mut plans: Vec<Plan>) -> Result<FileRevisions> {
        self.require_recovered(receipt.selection.agent)?;
        let id = receipt.selection.id();
        let path = self.target_path(&id);
        let bytes = serde_json::to_vec_pretty(&receipt).map_err(|e| e.to_string())?;
        let pre = read_current(&path)?;
        let prior: Option<Receipt> = read_json(&path)?;
        if prior.as_ref().map(|r| &r.version) != self.targets.get(&id).map(|r| &r.version) {
            return Err("本机接入记录已变化，请重试".into());
        }
        if let Some(stage) = &mut self.staged_edits {
            let revisions = written_revisions(&plans);
            let agent = receipt.selection.agent;
            stage.target(id, receipt, Plan::new(path, pre, Some(bytes)));
            stage.add(agent, plans)?;
            return Ok(revisions);
        }
        let _locks = super::native_locks::acquire(
            receipt.selection.agent,
            plans.iter().filter(|p| !p.is_noop()).map(|p| &p.path),
        )?;
        let revisions = written_revisions(&plans);
        plans.push(Plan::new(path, pre, Some(bytes)));
        let intent = self.intent(&id);
        let journal = self.journal(&id);
        if journal.exists() {
            return Err("当前目标有未完成的配置操作，请先重试恢复".into());
        }
        save_json(&intent, &receipt)?;
        let result = transaction::commit(&journal, &plans);
        if !journal.exists() {
            let _ = fs::remove_file(&intent);
        }
        if let Err(e) = result {
            if journal.exists() {
                self.registry.publish(&id, None);
                self.targets
                    .entry(id.clone())
                    .or_insert_with(|| receipt.clone());
                self.problems.insert(id.clone(), e.clone());
            } else {
                for file in &receipt.files {
                    file.cleanup(&self.vault);
                }
            }
            return Err(e);
        }
        if let Some(old) = self.targets.insert(id.clone(), receipt) {
            for file in old.files {
                file.cleanup(&self.vault);
            }
        }
        self.problems.remove(&id);
        Ok(revisions)
    }
    pub(super) fn install(
        &mut self,
        selection: Selection,
        expect: Option<&FileRevisions>,
    ) -> Result<FileRevisions> {
        let id = selection.id();
        let source = self
            .sources
            .effective(&selection.upstream_id, Some(selection.agent))?;
        self.sources
            .check_current(&self.root.join("upstreams.json"))?;
        self.check_access(&source)?;
        let auth = source.headers(&self.vault)?;
        let credential_version = source.credential_version.clone().ok_or("请先设置密钥")?;
        let docs = self.docs(&selection)?;
        let token = self.local_token(&selection, &credential_version, &docs)?;
        let docs = self.render_documents(&selection, docs, &token.value)?;
        if let Some(expected) = expect
            && docs
                .iter()
                .map(|d| (d.path.clone(), d.revision()))
                .collect::<BTreeMap<_, _>>()
                != *expected
        {
            return Err("配置在预览后被修改，请重新预览".into());
        }
        if self
            .targets
            .get(&id)
            .is_some_and(|r| r.selection == selection)
            && self.registry.find(&id).is_some()
        {
            return Ok(FileRevisions::new());
        }
        let version = random_id()?;
        let binding = Binding::new(
            &selection,
            version,
            source,
            self.vault.clone(),
            &auth,
            &token.value,
        );
        self.commit_documents(selection, docs, token, credential_version, binding)
    }
    pub(super) fn commit_documents(
        &mut self,
        selection: Selection,
        docs: Vec<Document>,
        token: LocalToken,
        credential_version: String,
        binding: Binding,
    ) -> Result<FileRevisions> {
        #[cfg(not(any(test, target_os = "macos", windows)))]
        drop(token);
        let id = selection.id();
        let mut plans = vec![];
        let mut files: Vec<Ownership> = vec![];
        for doc in docs {
            let prepared = if let Some(stage) = &mut self.staged_edits {
                doc.prepare_with(|id, value| {
                    stage.backup(id, value);
                    Ok(())
                })
            } else {
                doc.prepare(&self.vault, true)
            };
            match prepared {
                Ok((plan, mut owned)) => {
                    for peer in self
                        .targets
                        .iter()
                        .filter(|(target, _)| **target != id)
                        .flat_map(|(_, receipt)| &receipt.files)
                    {
                        owned.share_structure(peer);
                    }
                    plans.push(plan);
                    files.push(owned);
                }
                Err(e) => {
                    if self.staged_edits.is_none() {
                        for f in files {
                            f.cleanup(&self.vault);
                        }
                    }
                    return Err(e);
                }
            }
        }
        let revisions = self.write_target(
            Receipt {
                schema_version: 1,
                #[cfg(any(test, target_os = "macos", windows))]
                codex_token: token.sealed,
                credential_version,
                selection,
                version: binding.version.clone(),
                files,
                resume: true,
                restored: BTreeMap::new(),
            },
            plans,
        )?;
        if let Some(stage) = &mut self.staged_edits {
            stage.binding(id, Some(binding));
        } else {
            self.registry.publish(&id, Some(binding));
        }
        Ok(revisions)
    }
    pub(super) fn detach(&mut self, id: &str, keep: bool) -> Result<()> {
        let Some(mut saved) = self.targets.get(id).cloned() else {
            return Err("未找到此目标".into());
        };
        let (docs, conflict) = self.prepare_detach(&mut saved).inspect_err(|e| {
            self.registry.publish(id, None);
            self.problems.insert(id.to_owned(), e.clone());
        })?;
        self.commit_detach(saved, docs, keep, conflict).map(drop)
    }

    fn prepare_detach(&self, saved: &mut Receipt) -> Result<(Vec<Document>, bool)> {
        let mut docs = self.client_documents(&saved.selection)?;
        if saved.selection.agent == super::Agent::Codex && !saved.selection.native {
            for file in &mut saved.files {
                if let Some(doc) = docs.iter().find(|d| d.path == file.path) {
                    file.follow_codex_defaults(doc, &mut saved.selection);
                }
            }
        }
        if saved.selection.agent == super::Agent::Codex
            && saved.selection.native
            && !saved.credential_version.is_empty()
        {
            for file in &mut saved.files {
                if let Some(doc) = docs.iter().find(|d| d.path == file.path)
                    && !file.matches_document(doc)
                {
                    file.skip_returned_codex_fields(doc, &self.vault)?;
                    #[cfg(any(test, target_os = "macos", windows))]
                    {
                        saved.codex_token = None;
                    }
                }
            }
        }
        let conflict = self.restore_documents(&mut docs, saved)?;
        Ok((docs, conflict))
    }
    pub(super) fn commit_detach(
        &mut self,
        saved: Receipt,
        docs: Vec<Document>,
        keep: bool,
        conflict: bool,
    ) -> Result<FileRevisions> {
        let id = &saved.selection.id();
        let mut plans = vec![];
        let mut restored = BTreeMap::new();
        for doc in docs {
            // Several providers can share one file. Only the fields we released
            // must still match when restoring this binding on next launch.
            let expected = saved
                .files
                .iter()
                .filter(|f| f.path == doc.path)
                .flat_map(Ownership::resume_keys)
                .map(|key| (key.to_vec(), doc.fingerprint(key)))
                .collect();
            restored.insert(doc.path.clone(), expected);
            let (plan, _) = doc.prepare(&self.vault, false)?;
            plans.push(plan);
        }
        let next = Receipt {
            files: vec![],
            restored,
            resume: keep && !conflict,
            #[cfg(any(test, target_os = "macos", windows))]
            codex_token: saved.codex_token.filter(|_| keep && !conflict),
            version: random_id()?,
            ..saved
        };
        let revisions = self.write_target(next, plans)?;
        if self.staged_edits.is_some() {
            return Ok(revisions);
        }
        self.registry.publish(id, None);
        if conflict {
            self.problems
                .insert(id.clone(), "部分字段由外部修改，已保留外部值".into());
        }
        if !keep {
            fs::remove_file(self.target_path(id)).map_err(|e| e.to_string())?;
            self.targets.remove(id);
        }
        Ok(revisions)
    }
    pub(crate) fn release(&mut self, id: &str) -> Result<()> {
        self.previews.retain(|_, p| p.selection.id() != id);
        self.finish_interrupted(id)?;
        if self.targets.contains_key(id) {
            self.detach(id, false)?;
        }
        Ok(())
    }
    pub(crate) fn shutdown(&mut self) -> Result<()> {
        self.discovery_keys.clear();
        let mut errors = Vec::new();
        let attached = self
            .targets
            .iter()
            .filter(|(id, r)| !r.files.is_empty() || self.intent(id).exists())
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in attached {
            let restore = self.finish_interrupted(&id).and_then(|()| {
                if self.targets.get(&id).is_some_and(|r| !r.files.is_empty()) {
                    self.detach(&id, true)
                } else {
                    Ok(())
                }
            });
            if let Err(error) = restore {
                self.problems.insert(id, error.clone());
                errors.push(error);
            }
        }
        if !errors.is_empty() {
            return Err(errors.join("，"));
        }
        self.endpoint = None;
        self.previews.clear();
        self.removal = None;
        Ok(())
    }
    fn unpublish_partial(&self, receipt: &Receipt, paths: &[PathBuf]) -> Result<()> {
        let id = receipt.selection.id();
        let journal = self.journal(&id);
        let undo = self.root.join("undo").join(format!("{id}.json"));
        transaction::recover(&undo, paths)?;
        let raw = serde_json::to_vec_pretty(receipt).map_err(|e| e.to_string())?;
        let changed = transaction::interrupted(&journal, paths, &raw)?;
        let mut restore = Vec::new();
        for file in &receipt.files {
            if !changed.contains(&file.path) {
                continue;
            }
            let mut doc = Document::load(&file.path, file.kind)?;
            doc.restore(file, &self.vault)?;
            restore.push(doc.prepare(&self.vault, false)?.0);
        }
        transaction::commit(&undo, &restore)?;
        transaction::discard(&journal, paths)
    }
    fn recover_intent(&mut self, receipt: &Receipt) -> Result<()> {
        let selection = &receipt.selection;
        let id = selection.id();
        let mut paths = selection
            .files(&self.home)?
            .into_iter()
            .map(|(path, _)| path)
            .collect::<Vec<_>>();
        let journal = self.journal(&id);
        let _locks = if journal.exists() {
            super::native_locks::acquire(selection.agent, paths.iter())?
        } else {
            vec![]
        };
        paths.push(self.target_path(&id));
        let can_finish = !selection.native
            && self.endpoint.is_some()
            && self
                .sources
                .effective(&selection.upstream_id, Some(selection.agent))
                .is_ok_and(|source| {
                    source.credential_version.as_ref() == Some(&receipt.credential_version)
                        && source.headers(&self.vault).is_ok()
                });
        if receipt.files.is_empty() {
            // A pending release has no new route to authorize.
            transaction::recover(&journal, &paths)?;
        } else if journal.exists()
            && (!can_finish || transaction::recover(&journal, &paths).is_err())
        {
            self.unpublish_partial(receipt, &paths)?;
        }
        let saved = read_json::<Receipt>(&self.target_path(&id))?;
        if saved.as_ref().is_none_or(|r| r.version != receipt.version) {
            for file in &receipt.files {
                file.cleanup(&self.vault);
            }
        }
        if let Some(saved) = saved {
            self.targets.insert(id.clone(), saved);
        } else {
            self.targets.remove(&id);
        }
        self.problems.remove(&id);
        fs::remove_file(self.intent(&id)).map_err(|e| e.to_string())?;
        Ok(())
    }
    fn finish_interrupted(&mut self, id: &str) -> Result<()> {
        if !self.targets.contains_key(id) {
            return Err("找不到受管目标".into());
        }
        if let Some(intent) = read_json::<Receipt>(&self.intent(id))? {
            if intent.schema_version != 1 || intent.selection.id() != id {
                return Err("待恢复的接入记录归属不明".into());
            }
            self.recover_intent(&intent)?;
        }
        if self.journal(id).exists() {
            return Err("接入恢复记录不完整，请保留原配置并检查恢复文件".into());
        }
        Ok(())
    }
    pub(crate) fn require_recovered(&self, agent: super::Agent) -> Result<()> {
        if self.waiting_for_recovery.contains(&agent) {
            return Err(self
                .problems
                .get("references")
                .cloned()
                .unwrap_or_else(|| "该智能体仍在等待配置恢复。".into()));
        }
        Ok(())
    }

    pub(crate) fn recover(&mut self) {
        let retrying = std::mem::take(&mut self.waiting_for_recovery);
        if let Err(error) = self.recover_reference_edits() {
            self.pause_reference_edits(&error);
        } else {
            self.problems.remove("references");
        }
        for folder in ["intent", "targets"] {
            let dir = self.root.join(folder);
            let entries = match fs::read_dir(&dir) {
                Ok(e) => e,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    self.problems.insert(folder.into(), e.to_string());
                    continue;
                }
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|v| v.to_str()) != Some("json") {
                    continue;
                }
                let Some(id) = path.file_stem().and_then(|v| v.to_str()) else {
                    continue;
                };
                let result = (|| -> Result<()> {
                    transaction::guard_path(&path)?;
                    let saved: Receipt = read_json(&path)?.ok_or("配置记录丢失")?;
                    if saved.schema_version != 1 || saved.selection.id() != id {
                        return Err("无法识别接入记录，已保留原文件".into());
                    }
                    let agent = saved.selection.agent;
                    if self.waiting_for_recovery.contains(&agent)
                        || (!retrying.is_empty() && !retrying.contains(&agent))
                    {
                        return Ok(());
                    }
                    if folder == "intent" {
                        self.targets
                            .entry(id.into())
                            .or_insert_with(|| saved.clone());
                        return self.recover_intent(&saved);
                    }
                    let active = !saved.files.is_empty();
                    let custom = saved.selection.upstream_id != crate::routing::PRESET;
                    self.targets.insert(id.into(), saved);
                    if self.endpoint.is_none() && self.journal(id).exists() {
                        return Ok(());
                    }
                    if active && !self.problems.contains_key(id) {
                        self.detach(id, true)?;
                    }
                    if custom {
                        self.problems
                            .insert(id.into(), "旧版自定义上游已停用，请切回原生直连。".into());
                    }
                    Ok(())
                })();
                if let Err(e) = result {
                    self.problems.insert(id.into(), e);
                }
            }
        }
    }
    pub(crate) fn retry(&mut self, id: &str) -> Result<()> {
        self.finish_interrupted(id)?;
        let Some(saved) = self.targets.get(id).cloned() else {
            return Ok(());
        };
        if saved.selection.upstream_id != crate::routing::PRESET {
            return Err("旧版上游已停用，请切回原生直连。".into());
        }
        if saved.selection.native {
            return Err("请在智能体中重新切换连接模式".into());
        }
        if !saved.resume {
            return Err("外部已接管，请重新预览后再应用".into());
        }
        let source = self
            .sources
            .effective(&saved.selection.upstream_id, Some(saved.selection.agent))?;
        if source.credential_version.as_ref() != Some(&saved.credential_version) {
            return Err("密钥已更换或撤销，请重新预览并确认应用".into());
        }
        let docs = saved.selection.documents(&self.home, false)?;
        if !saved.restored.is_empty() {
            self.check_restored_fields(&saved, &docs)?;
        }
        let revisions = docs
            .iter()
            .map(|doc| (doc.path.clone(), doc.revision()))
            .collect();
        self.install(saved.selection, Some(&revisions)).map(drop)
    }
    pub(crate) fn resume(&mut self) {
        let todo = self
            .targets
            .iter()
            .filter(|(id, r)| {
                !r.selection.native
                    && !self.waiting_for_recovery.contains(&r.selection.agent)
                    && !self.prefers_direct(r.selection.agent)
                    && r.resume
                    && !self.problems.contains_key(*id)
                    && self.registry.find(id).is_none()
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in todo {
            if let Err(error) = self.retry(&id) {
                self.problems.insert(id, error);
            }
        }
    }
}
