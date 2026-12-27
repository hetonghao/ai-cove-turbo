//! Model candidates, per-client configuration and local bindings.
mod candidates;

pub(crate) use crate::cc_switch::api_format::ApiFormat;
pub(crate) type Result<T> = std::result::Result<T, String>;

pub(crate) const CC_SWITCH_PLACEHOLDER: &str = "PROXY_MANAGED";

pub(crate) fn is_proxy_token(key: &str) -> bool {
    key.starts_with(LOCAL_PREFIX) || key == CC_SWITCH_PLACEHOLDER
}

use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path};

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    transaction::guard_path(path)?;
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| format!("无法解析 {}，已保留原文件", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
fn save_json(path: &Path, value: &impl Serialize) -> Result<()> {
    transaction::guard_path(path)?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let parent = path.parent().ok_or("缺少配置目录")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    transaction::guard_path(path)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    tmp.write_all(&bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    tmp.persist(path).map_err(|e| e.error.to_string())?;
    Ok(())
}

mod upstreams;

mod transaction;

mod document;

mod adapters;

pub(crate) mod application;
pub(crate) mod commands;
mod registry;
pub(crate) use adapters::{Agent, is_cove_address};
pub(crate) use application::Manager;
pub(crate) use candidates::{Candidate, Discovery, discover};
pub(crate) use registry::{Binding, Registry};
#[cfg(test)]
pub(crate) use upstreams::NewUpstream;
pub(crate) use upstreams::{LOCAL_PREFIX, PRESET};
#[cfg(test)]
mod tests;
