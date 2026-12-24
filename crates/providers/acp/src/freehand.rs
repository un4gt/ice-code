//! FreeHand 0.1.6 only returns a session ID over ACP. Its session settings
//! reflect the resolved gateway, CLI overrides and selected model.

use std::{
    env, fs,
    io::{BufReader, Read},
    path::{Path, PathBuf},
};

use serde::Deserialize;

use super::{Config, Session};

/// Use the CLI's own Python environment for its ACP extension. Leave binaries,
/// shell wrappers and other ACP agents on their configured launch path.
#[cfg(unix)]
pub(super) fn acp_command(program: &Path, args: &[String]) -> Option<tokio::process::Command> {
    use std::os::unix::fs::PermissionsExt;

    if program.file_name()? != "freehand" || args.last()? != "acp" {
        return None;
    }
    let meta = fs::metadata(program).ok()?;
    if !meta.is_file() || meta.len() > 4096 || meta.permissions().mode() & 0o111 == 0 {
        return None;
    }
    let mut launcher = String::new();
    fs::File::open(program)
        .ok()?
        .take(4096)
        .read_to_string(&mut launcher)
        .ok()?;
    let interpreter = Path::new(launcher.lines().next()?.strip_prefix("#!")?.trim());
    if !interpreter.is_absolute()
        || !interpreter.file_name()?.to_str()?.starts_with("python")
        || !launcher
            .lines()
            .any(|line| line.trim() == "from freehand.cli import main")
    {
        return None;
    }
    // Isolated mode keeps imports out of the project directory. Do not
    // canonicalize the interpreter: its venv is selected by the symlink path.
    let mut command = ice_provider::command::new(interpreter);
    command
        .args(["-I", "-B", "-c", include_str!("freehand/acp.py")])
        .arg(program);
    Some(command)
}

#[derive(Deserialize)]
struct SessionConfig {
    model: String,
    workdir: PathBuf,
}

pub(super) async fn session_model(config: &Config, session: &Session) -> Option<String> {
    let id = &session.id;
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let variable = |key: &str| {
        config
            .env
            .get(key)
            .map(PathBuf::from)
            .or_else(|| env::var_os(key).map(PathBuf::from))
            .filter(|value| !value.as_os_str().is_empty())
    };
    let home = variable("FREEHAND_HOME").or_else(|| {
        let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        variable(key)
            .or_else(env::home_dir)
            .map(|home| home.join(".freehand"))
    })?;
    let cwd = session.cwd.clone();
    let directory = cwd.join(home).join("sessions").join(id);
    tokio::task::spawn_blocking(move || read_model(&directory, &cwd))
        .await
        .ok()?
}

fn read_model(directory: &Path, cwd: &Path) -> Option<String> {
    let file = directory.join("config.json");
    if !fs::symlink_metadata(directory).ok()?.is_dir()
        || !fs::symlink_metadata(&file).ok()?.is_file()
    {
        return None;
    }
    let input = fs::File::open(file).ok()?.take(1024 * 1024);
    let config: SessionConfig = serde_json::from_reader(BufReader::new(input)).ok()?;
    if !config.workdir.is_absolute()
        || config.workdir.canonicalize().ok()? != cwd.canonicalize().ok()?
    {
        return None;
    }
    let model = config.model.trim();
    if model.is_empty() || model.len() > 256 || model.chars().any(char::is_control) {
        return None;
    }
    Some(model.to_owned())
}
