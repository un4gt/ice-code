use std::{ffi::OsStr, io, path::Path};

#[cfg(not(windows))]
use ice_provider::command::configured;
#[cfg(windows)]
use ice_provider::command::new;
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
    environment: &ice::provider::mcp_environment::McpEnvironment,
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
