use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::Path,
    sync::{Mutex, PoisonError},
};

pub(super) struct DesktopInstance(Mutex<Option<File>>);

impl DesktopInstance {
    pub(super) fn try_acquire(data_dir: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(data_dir)?;
        // Keep the file in place so concurrent launches always lock the same inode.
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(data_dir.join("desktop-instance.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(Mutex::new(Some(file))))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    pub(super) fn release_for_restart(&self) {
        drop(self.0.lock().unwrap_or_else(PoisonError::into_inner).take());
    }
}

#[cfg(test)]
mod tests {
    use super::DesktopInstance;
    use std::io;

    #[test]
    fn second_launch_cannot_claim_the_profile_until_restart_releases_it() -> io::Result<()> {
        let data_dir = tempfile::tempdir()?;
        let running = DesktopInstance::try_acquire(data_dir.path())?
            .ok_or_else(|| io::Error::other("the first launch failed to acquire the profile"))?;
        assert!(DesktopInstance::try_acquire(data_dir.path())?.is_none());

        running.release_for_restart();
        let restarted = DesktopInstance::try_acquire(data_dir.path())?
            .ok_or_else(|| io::Error::other("restart failed to reacquire the profile"))?;
        drop(running);
        assert!(DesktopInstance::try_acquire(data_dir.path())?.is_none());

        drop(restarted);
        assert!(DesktopInstance::try_acquire(data_dir.path())?.is_some());
        Ok(())
    }
}
