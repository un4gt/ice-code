use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

use tokio::process::Command;

#[cfg(windows)]
mod windows;

pub(crate) async fn resolve(executable: &OsStr) -> io::Result<Command> {
    resolve_runtime(executable, &mut Default::default()).await
}

pub(crate) async fn resolve_runtime(
    executable: &OsStr,
    runtime: &mut crate::provider::registry::ProviderRuntime,
) -> io::Result<Command> {
    resolve_with_environment(executable, runtime, &Default::default()).await
}

pub(crate) async fn resolve_with_environment(
    executable: &OsStr,
    runtime: &mut crate::provider::registry::ProviderRuntime,
    environment: &t3coder_core::provider::mcp_environment::McpEnvironment,
) -> io::Result<Command> {
    let located = crate::provider::discovery::resolve(
        Path::new(executable),
        None,
        &["exe", "com", "cmd", "bat"],
    )
    .await?;
    located.report(runtime);
    #[cfg(windows)]
    let mut command = windows::command_for(&located.program, Some(located.path.clone()))?;
    #[cfg(not(windows))]
    let mut command = configured(located.program.as_os_str())?;
    runtime.resolved_path = Some(command.as_std().get_program().into());
    located.apply(&mut command);
    #[cfg(windows)]
    crate::provider::discovery::apply_codex_profile(&mut command, environment).await;
    #[cfg(not(windows))]
    let _ = environment;
    Ok(command)
}

pub(in crate::provider) fn configured(executable: &OsStr) -> io::Result<Command> {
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

fn new(program: &Path) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = Command::new(program);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command
}
