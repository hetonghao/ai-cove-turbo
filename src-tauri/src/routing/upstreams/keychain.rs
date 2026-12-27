//! The login keychain used by keyring is file-based. Its legacy prompt
//! preference is process-wide, so exclude normal vault operations while it
//! is disabled. Never change a keychain's ACL or the user's unlock settings.
use super::{Result, STORE_ERROR};
use std::sync::{RwLock, RwLockReadGuard};

static ACCESS: RwLock<()> = RwLock::new(());

unsafe extern "C" {
    fn SecKeychainGetUserInteractionAllowed(allowed: *mut u8) -> i32;
    fn SecKeychainSetUserInteractionAllowed(allowed: u8) -> i32;
}

pub(super) fn normal_access() -> Result<RwLockReadGuard<'static, ()>> {
    ACCESS.read().map_err(|_| STORE_ERROR.to_owned())
}

fn interaction_allowed() -> Option<u8> {
    let mut allowed = 0;
    // SAFETY: Security.framework writes one Darwin Boolean to this live byte.
    let status = unsafe { SecKeychainGetUserInteractionAllowed(&raw mut allowed) };
    (status == 0).then_some(allowed)
}

struct RestoreInteraction(u8);

impl Drop for RestoreInteraction {
    fn drop(&mut self) {
        // SAFETY: the exclusive guard is still held and this was the prior setting.
        unsafe { SecKeychainSetUserInteractionAllowed(self.0) };
    }
}

pub(super) fn silently<T>(operation: impl FnOnce() -> Option<T>) -> Option<T> {
    let _access = ACCESS.write().ok()?;
    let previous = interaction_allowed()?;
    // SAFETY: the lock serializes this process-local preference with all vault calls.
    if unsafe { SecKeychainSetUserInteractionAllowed(0) } != 0 {
        return None;
    }
    let _restore = RestoreInteraction(previous);
    operation()
}

#[cfg(not(test))]
pub(super) fn remove_silently(service: &str, id: &str) -> Result<()> {
    use security_framework::{
        item::{ItemClass, ItemSearchOptions},
        os::macos::keychain::{SecKeychain, SecPreferencesDomain},
    };

    // As with other retired versions, cleanup is best effort. The new
    // credential and its unique version have already been committed.
    silently(|| {
        let user = SecKeychain::default_for_domain(SecPreferencesDomain::User).ok()?;
        ItemSearchOptions::new()
            .keychains(&[user])
            .class(ItemClass::generic_password())
            .service(service)
            .account(id)
            .delete()
            .ok()
    })
    .ok_or_else(|| STORE_ERROR.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_suppresses_ui_only_for_its_own_lookup() -> Result<()> {
        let previous = interaction_allowed().ok_or("interaction status")?;
        assert_eq!(silently(interaction_allowed), Some(0));
        assert_eq!(interaction_allowed(), Some(previous));
        let result: Option<()> = silently(|| {
            assert_eq!(interaction_allowed(), Some(0));
            assert!(ACCESS.try_read().is_err());
            None
        });
        assert!(result.is_none());
        let _normal = normal_access()?;
        assert_eq!(interaction_allowed(), Some(previous));
        Ok(())
    }
}
