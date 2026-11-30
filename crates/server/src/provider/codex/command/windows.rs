use std::{ffi::OsString, io, path::Path};

use tokio::process::Command;

mod npm;

pub(super) fn command_for(program: &Path, path: Option<OsString>) -> io::Result<Command> {
    if let Some(install) = npm::Installed::find(program) {
        return install.command(path);
    }
    let mut command = super::new(program);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    Ok(command)
}
