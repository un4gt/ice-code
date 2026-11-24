use std::{
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

use rustix::process::geteuid;

use crate::desktop_ipc;

pub(super) struct Socket {
    path: PathBuf,
    device: u64,
    inode: u64,
    _lock: File,
}

pub(super) fn directory() -> PathBuf {
    PathBuf::from(format!("/tmp/ice-{}", geteuid().as_raw()))
}

pub(super) fn check_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.uid() != geteuid().as_raw() || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "Desktop socket directory must be private and owned by this user: {}",
                path.display()
            ),
        ));
    }
    Ok(())
}

pub(super) fn bind(path: PathBuf) -> io::Result<(desktop_ipc::Listener, Socket)> {
    let directory = path.parent().expect("socket has a parent directory");
    match DirBuilder::new().mode(0o700).create(directory) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    check_directory(directory)?;

    // Leave the lock file in place so contenders always lock the same inode.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => io::Error::new(
            io::ErrorKind::AddrInUse,
            "The ice code desktop is already running for this data directory",
        ),
        TryLockError::Error(error) => error,
    })?;

    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_socket() => fs::remove_file(&path)?,
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("Desktop socket path is occupied: {}", path.display()),
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let listener = desktop_ipc::Listener::bind(&path)?;
    let metadata = fs::symlink_metadata(&path)?;
    let socket = Socket {
        path,
        device: metadata.dev(),
        inode: metadata.ino(),
        _lock: lock,
    };
    fs::set_permissions(&socket.path, fs::Permissions::from_mode(0o600))?;
    Ok((listener, socket))
}

impl Drop for Socket {
    fn drop(&mut self) {
        if let Ok(metadata) = fs::symlink_metadata(&self.path)
            && metadata.file_type().is_socket()
            && metadata.dev() == self.device
            && metadata.ino() == self.inode
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
