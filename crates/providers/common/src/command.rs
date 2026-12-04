use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

use tokio::process::Command;

pub fn configured(executable: &OsStr) -> io::Result<Command> {
    Ok(new(&configured_path(executable)?))
}

fn configured_path(executable: &OsStr) -> io::Result<PathBuf> {
    let path = Path::new(executable);
    // An explicit relative path is relative to ice code, even if the caller sets a child cwd.
    if path.is_absolute() || path.components().count() <= 1 {
        Ok(path.to_owned())
    } else {
        std::path::absolute(path)
    }
}

pub fn new(program: &Path) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
}
