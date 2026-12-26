//! Commit or restore a single target. Publish the binding only after client files
//! and the matching receipt have all been committed and read back.
use super::{Binding, Manager, Ownership, Receipt, Result, Selection, random_id};
use crate::routing::{
    LOCAL_PREFIX, read_json, save_json,
    transaction::{self, Plan, read_current},
};
use std::{collections::BTreeMap, fs, path::PathBuf};

impl Manager {
    fn intent(&self, id: &str) -> PathBuf {
        self.root.join("intent").join(format!("{id}.json"))
    }
    fn write_target(&mut self, receipt: Receipt, mut plans: Vec<Plan>) -> Result<()> {
        let id = receipt.selection.id();
        let path = self.target_path(&id);
        let bytes = serde_json::to_vec_pretty(&receipt).map_err(|e| e.to_string())?;
        let pre = read_current(&path)?;
        let prior: Option<Receipt> = read_json(&path)?;
        if prior.as_ref().map(|r| &r.version) != self.targets.get(&id).map(|r| &r.version) {
            return Err("本机接入记录已变化，请重试".into());
        }
        plans.push(Plan::new(path, pre, Some(bytes)));
        let intent = self.intent(&id);
        let journal = self.journal(&id);
        if journal.exists() {
            return Err("当前目标有未完成的配置操作，请先重试恢复".into());
        }
        save_json(&intent, &receipt.selection)?;
        let result = transaction::commit(&journal, &plans);
        if !journal.exists() {
            let _ = fs::remove_file(&intent);
        }
        if let Err(e) = result {
            if journal.exists() {
                self.registry.publish(&id, None);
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
        Ok(())
    }
    pub(super) fn install(
        &mut self,
        selection: Selection,
        expect: Option<&BTreeMap<PathBuf, Option<String>>>,
    ) -> Result<()> {
        let id = selection.id();
        let source = self.sources.get(&selection.upstream_id)?.clone();
        self.sources
            .check_current(&self.root.join("upstreams.json"))?;
        let auth = source.headers(&self.vault)?;
        let credential_version = source.credential_version.clone().ok_or("请先设置密钥")?;
        let token = format!("{LOCAL_PREFIX}{}", random_id()?);
        let docs = self.render(&selection, &token)?;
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
            return Ok(());
        }
        let version = random_id()?;
        let binding = Binding::new(&selection, version.clone(), source, auth, &token);
        let mut plans = vec![];
        let mut files: Vec<Ownership> = vec![];
        for doc in docs {
            match doc.prepare(&self.vault, true) {
                Ok((plan, owned)) => {
                    plans.push(plan);
                    files.push(owned);
                }
                Err(e) => {
                    for f in files {
                        f.cleanup(&self.vault);
                    }
                    return Err(e);
                }
            }
        }
        self.write_target(
            Receipt {
                schema_version: 1,
                credential_version,
                selection,
                version,
                files,
                resume: true,
                restored: BTreeMap::new(),
            },
            plans,
        )?;
        self.registry.publish(&id, Some(binding));
        Ok(())
    }
    fn detach(&mut self, id: &str, keep: bool) -> Result<()> {
        let Some(saved) = self.targets.get(id).cloned() else {
            return Err("未找到此目标".into());
        };
        let (docs, conflict) = self.docs(&saved.selection, true).inspect_err(|e| {
            self.registry.publish(id, None);
            self.problems.insert(id.to_owned(), e.clone());
        })?;
        let mut plans = vec![];
        let mut restored = BTreeMap::new();
        for doc in docs {
            // Several providers can share one file. Only the fields we released
            // must still match when restoring this binding on next launch.
            let expected = saved
                .files
                .iter()
                .filter(|f| f.path == doc.path)
                .flat_map(Ownership::keys)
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
            version: random_id()?,
            ..saved
        };
        self.write_target(next, plans)?;
        self.registry.publish(id, None);
        if conflict {
            self.problems
                .insert(id.to_owned(), "部分字段由外部修改，已保留外部值".into());
        }
        if !keep {
            fs::remove_file(self.target_path(id)).map_err(|e| e.to_string())?;
            self.targets.remove(id);
        }
        Ok(())
    }
    pub(crate) fn release(&mut self, id: &str) -> Result<()> {
        self.previews.retain(|_, p| p.selection.id() != id);
        self.detach(id, false)
    }
    pub(crate) fn shutdown(&mut self) -> Result<()> {
        let mut errors = Vec::new();
        let attached = self
            .targets
            .iter()
            .filter(|(_, r)| !r.files.is_empty())
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in attached {
            if let Err(error) = self.detach(&id, true) {
                self.problems.insert(id, error.clone());
                errors.push(error);
            }
        }
        if !errors.is_empty() {
            return Err(errors.join("，"));
        }
        self.endpoint = None;
        self.previews.clear();
        Ok(())
    }
    fn recover_intent(&self, selection: &Selection) -> Result<()> {
        let id = selection.id();
        let mut paths = selection
            .files(&self.home)?
            .into_iter()
            .map(|(path, _)| path)
            .collect::<Vec<_>>();
        paths.push(self.target_path(&id));
        transaction::recover(&self.journal(&id), &paths)?;
        let _ = fs::remove_file(self.intent(&id));
        Ok(())
    }
    pub(crate) fn recover(&mut self) {
        for folder in ["intent", "targets"] {
            if self.endpoint.is_none() && folder == "intent" {
                continue;
            }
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
                    if folder == "intent" {
                        let selection: Selection = read_json(&path)?.ok_or("恢复记录丢失")?;
                        if selection.id() != id {
                            return Err("恢复目标不匹配".into());
                        }
                        return self.recover_intent(&selection);
                    }
                    let saved: Receipt = read_json(&path)?.ok_or("配置记录丢失")?;
                    if saved.schema_version != 1 || saved.selection.id() != id {
                        return Err("无法识别接入记录，已保留原文件".into());
                    }
                    let active = !saved.files.is_empty();
                    self.targets.insert(id.into(), saved);
                    if self.endpoint.is_none() && self.journal(id).exists() {
                        return Ok(());
                    }
                    if active && !self.problems.contains_key(id) {
                        self.detach(id, true)?;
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
        let saved = self.targets.get(id).cloned().ok_or("找不到受管目标")?;
        if self.journal(id).exists() {
            self.recover_intent(&saved.selection)?;
            let updated: Receipt =
                read_json(&self.target_path(id))?.ok_or("原接入记录已变化，请重新预览")?;
            self.targets.insert(id.into(), updated);
        }
        let saved = self.targets.get(id).cloned().ok_or("找不到受管目标")?;
        if !saved.resume {
            return Err("外部已接管，请重新预览后再应用".into());
        }
        let source = self.sources.get(&saved.selection.upstream_id)?;
        if source.credential_version.as_ref() != Some(&saved.credential_version) {
            return Err("密钥已更换或撤销，请重新预览并确认应用".into());
        }
        let mut revisions = BTreeMap::new();
        for doc in saved.selection.documents(&self.home, false)? {
            if !saved.restored.is_empty() {
                let owned = saved
                    .restored
                    .get(&doc.path)
                    .ok_or("配置位置已变更，请重新预览")?;
                if owned.iter().any(|(k, v)| doc.fingerprint(k) != *v) {
                    return Err("退出后配置已变化，保留外部修改，请重新预览".into());
                }
            }
            revisions.insert(doc.path.clone(), doc.revision());
        }
        self.install(saved.selection, Some(&revisions))
    }
    pub(crate) fn resume(&mut self) {
        let todo = self
            .targets
            .iter()
            .filter(|(id, r)| {
                r.resume && !self.problems.contains_key(*id) && self.registry.find(id).is_none()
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
