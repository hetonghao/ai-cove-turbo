//! Session authorization for the model picker. The proxy and restore operations
//! continue to check their own credentials directly with the system store.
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
        let value = match access {
            KeyAccess::Silent => vault.read_silently(&id)?,
            KeyAccess::Authorized if source.owner.is_none() => {
                vault.get(&id).map_err(|_| ACCESS_REQUIRED.to_owned())?
            }
            KeyAccess::Authorized => vault.get(&id)?,
        };
        self.remember(source, vault, &value);
        Ok(value)
    }
}

impl Vault {
    #[cfg(all(not(test), target_os = "macos"))]
    fn read_silently(&self, id: &str) -> Result<String> {
        super::keychain::silently(|| self.entry(id).ok()?.get_password().ok())
            .ok_or_else(|| ACCESS_REQUIRED.into())
    }

    #[cfg(any(test, not(target_os = "macos")))]
    fn read_silently(&self, id: &str) -> Result<String> {
        #[cfg(test)]
        if self.locked.load(std::sync::atomic::Ordering::Acquire) {
            return Err(ACCESS_REQUIRED.into());
        }
        self.get(id)
    }

    #[cfg(test)]
    fn item_stamp(&self, id: &str) -> Option<String> {
        if self.locked.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        self.entries
            .lock()
            .ok()?
            .get(id)
            .map(|(stamp, _)| stamp.clone())
    }

    #[cfg(all(not(test), not(target_os = "macos")))]
    fn item_stamp(&self, _: &str) -> Option<String> {
        // Keep the system read on platforms without a non-interactive metadata check.
        None
    }

    #[cfg(all(not(test), target_os = "macos"))]
    fn item_stamp(&self, id: &str) -> Option<String> {
        super::keychain::silently(|| self.keychain_stamp(id))
    }

    #[cfg(all(not(test), target_os = "macos"))]
    fn keychain_stamp(&self, id: &str) -> Option<String> {
        use core_foundation::base::TCFType;
        use security_framework::{
            item::{ItemClass, ItemSearchOptions, SearchResult},
            os::macos::keychain::{SecKeychain, SecPreferencesDomain},
        };

        // keyring's apple-native backend uses the user's default file keychain.
        // Query only status and attributes here, never password data or an unlock.
        unsafe extern "C" {
            fn SecKeychainGetStatus(keychain: *const std::ffi::c_void, status: *mut u32) -> i32;
        }
        const UNLOCKED_AND_READABLE: u32 = 1 | 2;
        let keychain = SecKeychain::default_for_domain(SecPreferencesDomain::User).ok()?;
        let mut status = 0;
        // SAFETY: the keychain is alive across the call and status is a writable UInt32.
        let result = unsafe { SecKeychainGetStatus(keychain.as_CFTypeRef(), &raw mut status) };
        if result != 0 || status & UNLOCKED_AND_READABLE != UNLOCKED_AND_READABLE {
            return None;
        }
        let items = ItemSearchOptions::new()
            .keychains(&[keychain])
            .class(ItemClass::generic_password())
            .service(self.service)
            .account(id)
            .load_attributes(true)
            .skip_authenticated_items(true)
            .search()
            .ok()?;
        let [SearchResult::Dict(attributes)] = items.as_slice() else {
            return None;
        };
        item_dates(attributes)
    }
}

// CFDate descriptions can include object addresses. Compare the values themselves.
#[cfg(target_os = "macos")]
fn item_dates(attributes: &core_foundation::dictionary::CFDictionary) -> Option<String> {
    use core_foundation::{
        base::{CFType, TCFType},
        date::CFDate,
        string::CFString,
    };
    let date = |name: &str| {
        let key = CFString::new(name);
        let raw = attributes.find(key.as_CFTypeRef())?;
        // SAFETY: the Security framework returns CF objects owned by this live dictionary.
        let value = unsafe { CFType::wrap_under_get_rule(*raw) };
        let time = value.downcast::<CFDate>()?.abs_time();
        time.is_finite().then_some(time.to_bits())
    };
    // kSecAttrCreationDate and kSecAttrModificationDate of the file-keychain item.
    Some(format!("{}|{}", date("cdat")?, date("mdat")?))
}

#[cfg(test)]
mod tests {
    use super::{DiscoveryKeys, KeyAccess, Result, Vault};
    use crate::routing::upstreams::{PRESET, Upstreams};

    #[cfg(target_os = "macos")]
    #[test]
    fn discovery_item_dates_use_values_across_independent_native_dictionaries() {
        use core_foundation::{date::CFDate, dictionary::CFDictionary, string::CFString};
        let dates = |modified| {
            CFDictionary::from_CFType_pairs(&[
                (CFString::new("cdat"), CFDate::new(42.0)),
                (CFString::new("mdat"), CFDate::new(modified)),
            ])
            .into_untyped()
        };
        let first = dates(123.25);
        assert!(super::item_dates(&first).is_some());
        assert_eq!(super::item_dates(&first), super::item_dates(&dates(123.25)));
        assert_ne!(super::item_dates(&first), super::item_dates(&dates(123.5)));
    }

    #[test]
    fn discovery_rechecks_the_system_item_without_reading_its_secret() -> Result<()> {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = dir.path().join("upstreams.json");
        let vault = Vault::default();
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
