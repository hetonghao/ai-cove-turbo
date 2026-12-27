//! Adapted from CC Switch 4.0.63, MIT © 2025 Jason Young.
//! live/engine.rs, mode/{state,operation}.rs and config.rs. The last file is the
//! routing receipt. It must not advance past a missing stage or an external edit.
use super::{Result, digest, read_json, save_json, upstreams::random_id};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

pub(super) fn read_current(path: &Path) -> Result<Option<Vec<u8>>> {
    guard_path(path)?;
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

pub(super) fn guard_path(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("请使用绝对配置路径".into());
    }
    for part in path.ancestors() {
        // macOS exposes the system temporary volume through these two root links.
        #[cfg(target_os = "macos")]
        if part == Path::new("/var") || part == Path::new("/tmp") {
            continue;
        }
        match fs::symlink_metadata(part) {
            Ok(m) if m.is_symlink() => {
                return Err(format!("{} 是链接，请使用仅导出", part.display()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

pub(super) struct Plan {
    pub path: PathBuf,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
}
impl Plan {
    pub(crate) const fn new(
        path: PathBuf,
        before: Option<Vec<u8>>,
        after: Option<Vec<u8>>,
    ) -> Self {
        Self {
            path,
            before,
            after,
        }
    }
    pub(crate) fn is_noop(&self) -> bool {
        self.before == self.after
    }
    fn describe(&self) -> Result<PendingFile> {
        let temp = || -> Result<PathBuf> {
            Ok(self
                .path
                .with_file_name(format!(".turbo-stage-{}", random_id()?)))
        };
        Ok(PendingFile {
            path: self.path.clone(),
            pre: self.before.as_deref().map(digest),
            planned: self.after.as_deref().map(digest),
            staged: self.after.as_ref().map(|_| temp()).transpose()?,
            rollback: self.before.as_ref().map(|_| temp()).transpose()?,
        })
    }
}

fn stage_write(stage: &Path, bytes: &[u8]) -> Result<()> {
    guard_path(stage)?;
    let parent = stage.parent().ok_or("无效的文件路径")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    guard_path(stage)?;
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(stage).map_err(|e| e.to_string())?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(stage);
        return Err(error.to_string());
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct PendingFile {
    path: PathBuf,
    pre: Option<String>,
    planned: Option<String>,
    staged: Option<PathBuf>,
    #[serde(default)]
    rollback: Option<PathBuf>,
}
impl PendingFile {
    fn check(&self) -> Result<()> {
        guard_path(&self.path)?;
        for stage in self.staged.iter().chain(self.rollback.iter()) {
            if stage.parent() != self.path.parent()
                || !stage
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(".turbo-stage-"))
            {
                return Err("暂存路径无效".into());
            }
            guard_path(stage)?;
        }
        Ok(())
    }
    fn current(&self) -> Result<Option<String>> {
        Ok(read_current(&self.path)?.as_deref().map(digest))
    }
    fn check_stage(&self) -> Result<()> {
        match (&self.staged, &self.planned) {
            (Some(stage), Some(expected))
                if read_current(stage)?.as_deref().map(digest).as_ref() == Some(expected) =>
            {
                Ok(())
            }
            (None, None) => Ok(()),
            _ => Err("暂存文件缺失或已被改写，需恢复配置".into()),
        }
    }
    fn publish(&self) -> Result<()> {
        self.check_stage()?;
        if self.current()? != self.pre {
            return Err("预览后文件已变化，请重新预览".into());
        }
        self.staged
            .as_ref()
            .map_or_else(
                || fs::remove_file(&self.path),
                |stage| fs::rename(stage, &self.path),
            )
            .map_err(|e| e.to_string())?;
        if self.current()? != self.planned {
            return Err("应用后配置校验失败".into());
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Pending {
    files: Vec<PendingFile>,
    published: bool,
}
impl Pending {
    fn register(journal: &Path, plans: &[Plan]) -> Result<Self> {
        guard_path(journal)?;
        if journal.try_exists().map_err(|e| e.to_string())? {
            return Err("有待恢复的配置变更，请先重试".into());
        }
        let mut pending = Self {
            files: vec![],
            published: false,
        };
        for plan in plans {
            if read_current(&plan.path)? != plan.before {
                return Err("预览后配置已变化，请重新预览".into());
            }
            if !plan.is_noop() {
                pending.files.push(plan.describe()?);
            }
        }
        // Record every stage (including rollback) before writing any client bytes.
        save_json(journal, &pending)?;
        Ok(pending)
    }
    fn stage(journal: &Path, plans: &[Plan]) -> Result<Self> {
        let pending = Self::register(journal, plans)?;
        for (file, plan) in pending
            .files
            .iter()
            .zip(plans.iter().filter(|p| !p.is_noop()))
        {
            if let (Some(stage), Some(bytes)) = (&file.staged, &plan.after)
                && let Err(error) = stage_write(stage, bytes)
            {
                pending.cleanup();
                fs::remove_file(journal).map_err(|e| e.to_string())?;
                return Err(error);
            }
        }
        Ok(pending)
    }
    fn mark_published(&mut self, journal: &Path) -> Result<()> {
        self.published = true;
        save_json(journal, self)
    }
    fn cleanup(&self) {
        for file in &self.files {
            if file.check().is_err() {
                continue;
            }
            for (name, expected) in [(&file.staged, &file.planned), (&file.rollback, &file.pre)] {
                if let (Some(path), Some(hash)) = (name, expected)
                    && read_current(path)
                        .ok()
                        .flatten()
                        .as_deref()
                        .map(digest)
                        .as_ref()
                        == Some(hash)
                {
                    let _ = fs::remove_file(path);
                }
            }
        }
    }
}

pub(super) fn commit(journal: &Path, plans: &[Plan]) -> Result<()> {
    if plans.iter().all(Plan::is_noop) {
        return Ok(());
    }
    let mut pending = Pending::stage(journal, plans)?;
    // CC Switch v4.0.63 abort_unpublished: an I/O error before the first
    // publish must not turn into a resumable operation on the next start.
    if let Err(error) = pending.mark_published(journal) {
        pending.cleanup();
        fs::remove_file(journal).map_err(|e| e.to_string())?;
        return Err(error);
    }
    let mut written: Vec<(&Plan, &PendingFile)> = Vec::new();
    for (plan, file) in plans.iter().filter(|p| !p.is_noop()).zip(&pending.files) {
        if let Err(err) = file.publish() {
            // If rollback cannot finish, the durable operation remains pending.
            for (undo, original) in written.into_iter().rev() {
                if read_current(&undo.path)? != undo.after {
                    return Err("外部配置已变化，部分文件待恢复".into());
                }
                if let (Some(stage), Some(bytes)) = (&original.rollback, &undo.before) {
                    stage_write(stage, bytes)?;
                }
                let inverse = PendingFile {
                    path: undo.path.clone(),
                    pre: original.planned.clone(),
                    planned: original.pre.clone(),
                    staged: original.rollback.clone(),
                    rollback: None,
                };
                inverse.publish()?;
            }
            pending.cleanup();
            fs::remove_file(journal).map_err(|e| e.to_string())?;
            return Err(err);
        }
        written.push((plan, file));
    }
    fs::remove_file(journal).map_err(|e| e.to_string())
}

// The paths are untrusted. Only use them to narrow an independently resolved
// client file list before acquiring its native locks for recovery.
pub(super) fn pending_paths(journal: &Path) -> Result<Vec<PathBuf>> {
    Ok(read_json::<Pending>(journal)?
        .into_iter()
        .flat_map(|p| p.files)
        .map(|f| f.path)
        .collect())
}

pub(super) fn recover(journal: &Path, allowed: &[PathBuf]) -> Result<()> {
    enum At {
        Pre,
        Planned,
        Elsewhere,
    }
    guard_path(journal)?;
    let Some(pending) = read_json::<Pending>(journal)? else {
        return Ok(());
    };
    let mut positions = vec![];
    for file in &pending.files {
        if !allowed.contains(&file.path) {
            return Err("恢复路径不属于此应用".into());
        }
        file.check()?;
        let current = file.current()?;
        positions.push(if current == file.planned {
            At::Planned
        } else if current == file.pre {
            At::Pre
        } else {
            At::Elsewhere
        });
    }
    if pending.published || positions.iter().any(|at| matches!(at, At::Planned)) {
        for (file, at) in pending.files.iter().zip(&positions) {
            match at {
                At::Elsewhere => return Err("外部已修改待恢复的文件，未发布配置".into()),
                At::Pre => file.check_stage()?,
                At::Planned => {}
            }
        }
        for (file, at) in pending.files.iter().zip(&positions) {
            if matches!(at, At::Pre) {
                file.publish()?;
            }
        }
    }
    pending.cleanup();
    fs::remove_file(journal).map_err(|e| e.to_string())
}

// Fallback for a partially installed target that can no longer roll forward.
// Only return client files with evidence of publication under this exact receipt.
pub(super) fn interrupted(
    journal: &Path,
    allowed: &[PathBuf],
    receipt: &[u8],
) -> Result<Vec<PathBuf>> {
    let pending = read_json::<Pending>(journal)?.ok_or("恢复记录缺失")?;
    let last = pending.files.last().ok_or("恢复记录为空")?;
    if allowed.last() != Some(&last.path) || last.planned != Some(digest(receipt)) {
        return Err("待恢复的接入版本不匹配".into());
    }
    let mut changed = vec![];
    for file in &pending.files {
        if !allowed.contains(&file.path) {
            return Err("无法确认待恢复的配置路径".into());
        }
        file.check()?;
        if file.path == last.path || !pending.published {
            continue;
        }
        let current = file.current()?;
        if current != file.pre
            && (current == file.planned || file.staged.as_ref().is_none_or(|s| !s.exists()))
        {
            changed.push(file.path.clone());
        }
    }
    Ok(changed)
}

pub(super) fn discard(journal: &Path, allowed: &[PathBuf]) -> Result<()> {
    if let Some(pending) = read_json::<Pending>(journal)? {
        if pending.files.iter().any(|f| !allowed.contains(&f.path)) {
            return Err("恢复路径不属于此应用".into());
        }
        pending.cleanup();
        fs::remove_file(journal).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_crash_before_publishing_is_discarded() -> Result<()> {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let file = tmp.path().join("config.json");
        let journal = tmp.path().join("journal");
        Pending::stage(
            &journal,
            &[Plan::new(file.clone(), None, Some(b"{}".to_vec()))],
        )?;
        recover(&journal, std::slice::from_ref(&file))?;
        assert!(!file.exists() && !journal.exists());
        Ok(())
    }
    #[test]
    fn managed_write_never_activates_skipped_files() -> Result<()> {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let first = tmp.path().join("one");
        let last = tmp.path().join("two");
        let journal = tmp.path().join("journal");
        let mut p = Pending::stage(
            &journal,
            &[
                Plan::new(first.clone(), None, Some(vec![1])),
                Plan::new(last.clone(), None, Some(vec![2])),
            ],
        )?;
        p.mark_published(&journal)?;
        fs::write(&first, b"external").map_err(|e| e.to_string())?;
        assert!(recover(&journal, &[first.clone(), last.clone()]).is_err());
        assert!(journal.exists() && !last.exists());
        assert_eq!(read_current(&first)?, Some(b"external".to_vec()));
        Ok(())
    }
    #[test]
    fn a_crash_halfway_through_publishing_rolls_forward() -> Result<()> {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let files = vec![
            tmp.path().join("models.json"),
            tmp.path().join("settings.json"),
        ];
        let journal = tmp.path().join("pending.json");
        let plans = files
            .iter()
            .map(|p| Plan::new(p.clone(), None, Some(b"{}".to_vec())))
            .collect::<Vec<_>>();
        {
            let mut tx = Pending::stage(&journal, &plans)?;
            tx.mark_published(&journal)?;
            tx.files.first().ok_or("missing")?.publish()?;
        }
        recover(&journal, &files)?;
        for path in &files {
            assert_eq!(read_current(path)?, Some(b"{}".to_vec()));
        }
        assert!(!journal.exists());
        recover(&journal, &files)
    }
}

#[cfg(test)]
pub(super) fn crash_after_first_file(journal: &Path, plans: &[Plan]) -> Result<()> {
    let mut pending = Pending::stage(journal, plans)?;
    pending.mark_published(journal)?;
    pending.files.first().ok_or("stage missing")?.publish()
}

#[test]
fn managed_write_recovers_before_and_after_publish() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let journal = tmp.path().join("pending.json");
    let path = tmp.path().join("client.json");
    let plans = [Plan::new(path.clone(), None, Some(b"{}".to_vec()))];
    let operation = Pending::register(&journal, &plans)?;
    let stage = operation.files[0].staged.as_ref().ok_or("stage")?;
    assert!(journal.exists() && !stage.exists());
    stage_write(stage, b"{}")?;
    let unrelated = tmp.path().join(".turbo-stage-user");
    fs::write(&unrelated, b"{}").map_err(|e| e.to_string())?;
    recover(&journal, std::slice::from_ref(&path))?;
    assert!(!stage.exists() && unrelated.exists() && !path.exists());
    let mut operation = Pending::stage(&journal, &plans)?;
    operation.mark_published(&journal)?;
    recover(&journal, std::slice::from_ref(&path))?;
    assert_eq!(read_current(&path)?, Some(b"{}".to_vec()));
    Ok(())
}
