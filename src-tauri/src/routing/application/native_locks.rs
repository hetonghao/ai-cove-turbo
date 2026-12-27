//! CC Switch v4.0.63 `dsh_config::FileLock`, `mcode_config::ConfigLock` and
//! `zcode_config::ZCodeFileLock`. MIT © 2025 Jason Young. Never steal a foreign lock.
use crate::routing::{Result, adapters::Agent, transaction::guard_path};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) enum NativeLock {
    Pid(PathBuf),
    Directory(PathBuf),
    Owner { dir: PathBuf, file: PathBuf },
}
impl Drop for NativeLock {
    fn drop(&mut self) {
        match self {
            Self::Pid(path) => {
                if fs::read_to_string(&*path)
                    .is_ok_and(|s| s.trim() == std::process::id().to_string())
                {
                    let _ = fs::remove_file(path);
                }
            }
            Self::Directory(dir) => {
                let _ = fs::remove_dir(dir);
            }
            Self::Owner { dir, file } => {
                let _ = fs::remove_file(file);
                let _ = fs::remove_dir(dir);
            }
        }
    }
}

pub(super) fn acquire<'a>(
    agent: Agent,
    paths: impl Iterator<Item = &'a PathBuf>,
) -> Result<Vec<NativeLock>> {
    if !matches!(agent, Agent::Mcode | Agent::Dsh | Agent::ZCode) {
        return Ok(vec![]);
    }
    let mut paths = paths.collect::<Vec<_>>();
    paths.sort_unstable();
    paths.dedup();
    let mut guards = Vec::new();
    for path in paths {
        guard_path(path)?;
        let mut name = path.as_os_str().to_os_string();
        name.push(".lock");
        let lock = PathBuf::from(name);
        fs::create_dir_all(lock.parent().ok_or("缺少配置目录")?).map_err(|e| e.to_string())?;
        guard_path(&lock)?;
        let result = match agent {
            Agent::Dsh => dsh_lock(&lock),
            Agent::ZCode => zcode_lock(&lock),
            _ => fs::create_dir(&lock).map(|()| NativeLock::Directory(lock)),
        };
        guards.push(result.map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                format!("{} 配置正在被其他程序写入，请稍后重试", agent.name())
            } else {
                e.to_string()
            }
        })?);
    }
    Ok(guards)
}

fn dsh_lock(lock: &Path) -> io::Result<NativeLock> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(lock)?;
    if let Err(e) = writeln!(file, "{}", std::process::id()) {
        drop(file);
        let _ = fs::remove_file(lock);
        return Err(e);
    }
    Ok(NativeLock::Pid(lock.to_owned()))
}

fn zcode_lock(dir: &Path) -> io::Result<NativeLock> {
    let pid = std::process::id();
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let created_at = time.as_millis();
    let token = format!("{pid}-{created_at}-{}", time.subsec_nanos());
    let file = dir.join(format!("owner-{token}.json"));
    fs::create_dir(dir)?;
    let guard = NativeLock::Owner {
        dir: dir.to_owned(),
        file: file.clone(),
    };
    let mut owner = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&file)?;
    writeln!(
        owner,
        "{}",
        serde_json::json!({"pid":pid,"createdAt":created_at,"token":token})
    )?;
    if fs::read_dir(dir)?.count() != 1 || !file.is_file() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    Ok(guard)
}
