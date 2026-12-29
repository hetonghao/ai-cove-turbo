//! Scope- and version-specific model picker authorization.
use super::{BTreeMap, Result, Upstream, Vault};
use zeroize::Zeroizing;

const ACCESS_REQUIRED: &str = "GLOBAL_KEY_ACCESS_REQUIRED";

#[derive(Clone, Copy)]
pub(in crate::routing) enum KeyAccess {
    Silent,
    Authorized,
}

struct AuthorizedKey {
    id: String,
    stamp: String,
    value: Zeroizing<String>,
}

#[derive(Default)]
pub(in crate::routing) struct DiscoveryKeys(BTreeMap<String, AuthorizedKey>);

impl DiscoveryKeys {
    pub(in crate::routing) fn clear(&mut self) {
        self.0.clear();
    }

    pub(in crate::routing) fn forget(&mut self, scope: &str) {
        self.0.remove(scope);
    }

    pub(in crate::routing) fn remember(&mut self, source: &Upstream, vault: &Vault, key: &str) {
        let Ok(id) = source.credential_id() else {
            return;
        };
        if let Some(stamp) = vault.item_stamp(&id) {
            self.0.insert(
                source.scope(),
                AuthorizedKey {
                    id,
                    stamp,
                    value: Zeroizing::new(key.to_owned()),
                },
            );
        }
    }

    pub(in crate::routing) fn read(
        &mut self,
        source: &Upstream,
        vault: &Vault,
        access: KeyAccess,
    ) -> Result<String> {
        let id = source.credential_id()?;
        let scope = source.scope();
        if let Some(entry) = self.0.get(&scope)
            && entry.id == id
            && vault.item_stamp(&id).as_ref() == Some(&entry.stamp)
        {
            return Ok(entry.value.to_string());
        }
        self.forget(&scope);
        let value = vault.read(&id, access).map_err(|error| {
            if source.owner.is_none() || matches!(access, KeyAccess::Silent) {
                ACCESS_REQUIRED.to_owned()
            } else {
                error
            }
        })?;
        self.remember(source, vault, &value);
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::{DiscoveryKeys, KeyAccess, Result, Vault};
    use crate::routing::upstreams::{PRESET, Upstreams};

    #[test]
    fn discovery_rechecks_the_encrypted_item_before_reusing_a_cached_secret() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = dir.path().join("upstreams.json");
        let vault = Vault::new(dir.path());
        let mut keys = DiscoveryKeys::default();
        let mut sources = Upstreams::open(&path)?;
        sources.set_key(&path, &vault, None, Some("first-fixture"), true)?;
        let source = sources.get(PRESET)?;
        let id = source.credential_id()?;
        assert_eq!(
            keys.read(source, &vault, KeyAccess::Silent)?,
            "first-fixture"
        );
        assert_eq!(
            keys.read(source, &vault, KeyAccess::Silent)?,
            "first-fixture"
        );
        assert_eq!(vault.reads.load(std::sync::atomic::Ordering::Relaxed), 1);
        vault.set(&id, "replaced-fixture")?;
        assert_eq!(
            keys.read(source, &vault, KeyAccess::Silent)?,
            "replaced-fixture"
        );
        vault.remove(&id)?;
        assert!(keys.read(source, &vault, KeyAccess::Silent).is_err());
        assert!(keys.0.is_empty());
        Ok(())
    }
}
