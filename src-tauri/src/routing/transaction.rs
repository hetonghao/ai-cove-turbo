//! Adapted from CC Switch 4.0.62, MIT © 2025 Jason Young.
//! live/engine.rs, mode/{state,operation}.rs and config.rs. The last file is the
//! routing receipt. It must not advance past a missing stage or an external edit.
use super::{Result, digest, read_json, save_json};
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
    fn stage(&self) -> Result<PendingFile> {
        let staged = self
            .after
            .as_deref()
            .map(|bytes| stage_write(&self.path, bytes))
            .transpose()?;
        Ok(PendingFile {
            path: self.path.clone(),
            pre: self.before.as_deref().map(digest),
            planned: self.after.as_deref().map(digest),
            staged,
        })
    }
}

fn stage_write(path: &Path, bytes: &[u8]) -> Result<PathBuf> {
    guard_path(path)?;
    let parent = path.parent().ok_or("无效的文件路径")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    guard_path(path)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".turbo-stage-")
        .tempfile_in(parent)
        .map_err(|e| e.to_string())?;
    tmp.write_all(bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    tmp.into_temp_path().keep().map_err(|e| e.error.to_string())
}

#[derive(Serialize, Deserialize)]
struct PendingFile {
    path: PathBuf,
    pre: Option<String>,
    planned: Option<String>,
    staged: Option<PathBuf>,
}
impl PendingFile {
    fn check(&self) -> Result<()> {
        guard_path(&self.path)?;
        if let Some(stage) = &self.staged {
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
    fn stage(journal: &Path, plans: &[Plan]) -> Result<Self> {
        let mut pending = Self {
            files: vec![],
            published: false,
        };
        guard_path(journal)?;
        if journal.try_exists().map_err(|e| e.to_string())? {
            return Err("有待恢复的配置变更，请先重试".into());
        }
        let result = (|| {
            for plan in plans {
                if read_current(&plan.path)? != plan.before {
                    return Err("预览后配置已变化，请重新预览".into());
                }
                if !plan.is_noop() {
                    pending.files.push(plan.stage()?);
                }
            }
            save_json(journal, &pending)
        })();
        if let Err(err) = result {
            pending.cleanup();
            return Err(err);
        }
        Ok(pending)
    }
    fn mark_published(&mut self, journal: &Path) -> Result<()> {
        self.published = true;
        save_json(journal, self)
    }
    fn cleanup(&self) {
        for file in &self.files {
            if let Some(stage) = &file.staged
                && file.check().is_ok()
                && file.check_stage().is_ok()
            {
                let _ = fs::remove_file(stage);
            }
        }
    }
}

pub(super) fn commit(journal: &Path, plans: &[Plan]) -> Result<()> {
    if plans.iter().all(Plan::is_noop) {
        return Ok(());
    }
    let mut pending = Pending::stage(journal, plans)?;
    pending.mark_published(journal)?;
    let mut written = Vec::new();
    for (plan, file) in plans.iter().filter(|p| !p.is_noop()).zip(&pending.files) {
        if let Err(err) = file.publish() {
            // If rollback cannot finish, the durable operation remains pending.
            for undo in written.into_iter().rev() {
                let undo: &Plan = undo;
                if read_current(&undo.path)? != undo.after {
                    return Err("外部配置已变化，部分文件待恢复".into());
                }
                let inverse = Plan::new(undo.path.clone(), undo.after.clone(), undo.before.clone())
                    .stage()?;
                inverse.publish()?;
            }
            pending.cleanup();
            fs::remove_file(journal).map_err(|e| e.to_string())?;
            return Err(err);
        }
        written.push(plan);
    }
    fs::remove_file(journal).map_err(|e| e.to_string())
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
