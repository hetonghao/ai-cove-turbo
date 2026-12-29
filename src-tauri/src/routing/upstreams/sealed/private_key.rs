//! The master is a separate owner-only file. Never follow a link, change the
//! permissions of an existing file or replace a key we could not validate.
use crate::routing::transaction::guard_path;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
#[cfg(target_os = "macos")]
use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

pub(super) type Bytes = Zeroizing<[u8; 32]>;

#[cfg(target_os = "macos")]
fn check_acl(file: &File) -> io::Result<()> {
    // macOS may grant additional users access through inherited ACLs even
    // when the POSIX mode is 0600. An absent extended ACL returns ENOENT.
    unsafe extern "C" {
        fn acl_get_fd(fd: libc::c_int) -> *mut libc::c_void;
        fn acl_free(acl: *mut libc::c_void) -> libc::c_int;
    }
    // SAFETY: this file owns the descriptor for the duration of the call.
    let acl = unsafe { acl_get_fd(file.as_raw_fd()) };
    if acl.is_null() {
        let error = io::Error::last_os_error();
        return if error.kind() == ErrorKind::NotFound {
            Ok(())
        } else {
            Err(error)
        };
    }
    // SAFETY: acl_get_fd returned a non-null, owned ACL.
    unsafe { acl_free(acl) };
    Err(ErrorKind::PermissionDenied.into())
}

fn check(file: &File, directory: bool) -> io::Result<()> {
    let meta = file.metadata()?;
    if !(if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    }) {
        return Err(ErrorKind::InvalidData.into());
    }
    #[cfg(unix)]
    if meta.mode() & 0o7777 != (if directory { 0o700 } else { 0o600 })
        || (!directory && meta.nlink() != 1)
    {
        return Err(ErrorKind::PermissionDenied.into());
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: geteuid takes no arguments and cannot fail.
        if meta.uid() != unsafe { libc::geteuid() } {
            return Err(ErrorKind::PermissionDenied.into());
        }
        check_acl(file)?;
    }
    Ok(())
}

fn open(path: &Path, directory: bool) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(target_os = "macos")]
    opts.custom_flags(
        libc::O_NOFOLLOW | libc::O_NONBLOCK | if directory { libc::O_DIRECTORY } else { 0 },
    );
    let file = opts.open(path)?;
    check(&file, directory)?;
    Ok(file)
}

fn directory(path: &Path) -> io::Result<&Path> {
    guard_path(path).map_err(|_| ErrorKind::PermissionDenied)?;
    path.parent().ok_or_else(|| ErrorKind::InvalidInput.into())
}

pub(super) fn read(path: &Path) -> io::Result<Option<Bytes>> {
    let dir = directory(path)?;
    #[cfg(unix)]
    if dir.try_exists()? {
        open(dir, true)?;
    }
    #[cfg(not(unix))]
    let _ = dir;
    let mut file = match open(path, false) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Zeroizing::new([0; 32]);
    if file.metadata()?.len() != 32 {
        return Err(ErrorKind::InvalidData.into());
    }
    file.read_exact(bytes.as_mut())?;
    Ok(Some(bytes))
}

pub(super) fn install(path: &Path, bytes: &Bytes) -> io::Result<()> {
    let dir = directory(path)?;
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.recursive(true).create(dir)?;
    directory(path)?;
    #[cfg(unix)]
    let folder = open(dir, true)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    check(temp.as_file(), false)?;
    temp.write_all(bytes.as_ref())?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    folder.sync_all()?;
    if read(path)?.as_ref() != Some(bytes) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(())
}
