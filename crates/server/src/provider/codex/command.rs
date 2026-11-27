use std::{ffi::OsStr, io, path::Path};

use tokio::process::Command;

#[cfg(windows)]
mod windows;

pub(crate) async fn resolve(executable: &OsStr) -> io::Result<Command> {
    #[cfg(windows)]
    if executable == OsStr::new("codex") {
        return windows::resolve().await;
    }

    configured(executable)
}

pub(in crate::provider) fn configured(executable: &OsStr) -> io::Result<Command> {
    let path = Path::new(executable);
    // An explicit relative path is relative to ice code, even if the caller sets a child cwd.
    let program = if path.is_absolute() || path.components().count() <= 1 {
        path.to_owned()
    } else {
        std::path::absolute(path)?
    };
    Ok(new(&program))
}

fn new(program: &Path) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
}
