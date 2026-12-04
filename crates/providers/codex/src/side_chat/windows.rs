use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use ice::{config::ConfigFile, workspace::open_directory};
use serde_json::{Value, json};
use tokio::{process::Command, time::timeout};
use uuid::Uuid;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE, FILE_SHARE_READ,
};

use super::{Connection, DISABLED_FEATURES, Runtime, SideChatReader, thread_params, verify_thread};
use crate::command;

const CHECK_TIMEOUT: Duration = Duration::from_secs(8);
const AUTH_ENV: &[&str] = &["CODEX_API_KEY", "CODEX_ACCESS_TOKEN", "OPENAI_API_KEY"];

fn require_reader(read_file: Option<SideChatReader>) -> io::Result<SideChatReader> {
    read_file.ok_or_else(|| io::Error::other("Missing Windows side chat file reader"))
}

pub(in super::super) async fn check(
    program: &OsStr,
    data: &Path,
    read_file: Option<SideChatReader>,
) -> io::Result<()> {
    let read_file = require_reader(read_file)?;
    let command = native_command(program).await?;
    let _ = auth_source(&command)?;
    let fixture = tempfile::Builder::new()
        .prefix("ice-side-chat-")
        .tempdir_in(data)?;
    let root = open_directory(fixture.path(), data, false)?;
    let state = directory(&root, "codex")?;
    let cwd = directory(&root, "cwd")?;
    let project = directory(&root, "project")?;
    fs::write(project.join("read.txt"), "ice-side-chat\n")?;
    if read_file(&project, Path::new("read.txt"))? != "ice-side-chat\n" {
        return Err(io::Error::other(
            "Windows could not verify the side chat file reader",
        ));
    }

    let cwd_text = protocol_path(&cwd)?;
    let mut connection = launch(command, &state, &cwd, false).await?;
    let result = timeout(CHECK_TIMEOUT, async {
        let mut params = json!({"ephemeral": true});
        thread_params("thread/start", cwd_text, &mut params);
        let reply = connection.request("thread/start", params).await?;
        let id = verify_thread(&reply, cwd_text)?;
        clear_environments(&mut connection, &id).await
    })
    .await;
    let _ = connection.shutdown().await;
    result.map_err(|_| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "Codex did not confirm the Windows side chat settings in time",
        )
    })?
}

pub(super) async fn connect(
    program: &OsStr,
    data: &Path,
    workspace: &Path,
    parent: &str,
    read_file: Option<SideChatReader>,
) -> io::Result<(Connection, Runtime)> {
    let read_file = require_reader(read_file)?;
    let command = native_command(program).await?;
    let data = open_directory(data, data, false)?;
    let workspace = open_directory(workspace, workspace, false)?;
    if data.starts_with(&workspace) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Side chat's data directory must be outside the project",
        ));
    }
    let base = directory(&data, "side-chat-codex")?;
    let name = Uuid::new_v5(&Uuid::NAMESPACE_OID, parent.as_bytes());
    let root = directory(&base, &format!("windows-{name}"))?;
    let state = directory(&root, "codex")?;
    let cwd = directory(&root, "cwd")?;
    let auth = auth_source(&command)?
        .map(|path| stage_auth(&path, &state))
        .transpose()?;
    let connection = launch(command, &state, &cwd, true).await?;
    Ok((
        connection,
        Runtime {
            cwd: protocol_path(&cwd)?.to_owned(),
            read_file,
            _auth: auth,
        },
    ))
}

pub(super) async fn clear_environments(
    connection: &mut Connection,
    thread: &str,
) -> io::Result<()> {
    connection
        .request::<Value>(
            "thread/settings/update",
            json!({"threadId": thread, "environments": []}),
        )
        .await?;
    let status: Value = connection
        .request(
            "mcpServerStatus/list",
            json!({"threadId": thread, "limit": 1, "detail": "toolsAndAuthOnly"}),
        )
        .await?;
    if status["data"].as_array().is_some_and(Vec::is_empty) && status["nextCursor"].is_null() {
        Ok(())
    } else {
        Err(io::Error::other(
            "Codex reported external MCP tools in a read-only side chat",
        ))
    }
}

pub(super) async fn read(
    workspace: &Path,
    runtime: &Runtime,
    arguments: &Value,
) -> io::Result<String> {
    let path = arguments["path"].as_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a relative file or directory path",
        )
    })?;
    let path = PathBuf::from(path);
    let workspace = workspace.to_owned();
    let read_file = runtime.read_file;
    tokio::task::spawn_blocking(move || read_file(&workspace, &path))
        .await
        .map_err(io::Error::other)?
}

async fn native_command(program: &OsStr) -> io::Result<Command> {
    let command = command::resolve(program).await?;
    let path = Path::new(command.as_std().get_program());
    if path.is_absolute()
        && path.is_file()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        Ok(command)
    } else {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Side chat needs the native Codex executable. Select codex.exe in Settings → Providers",
        ))
    }
}

fn directory(root: &Path, name: &str) -> io::Result<PathBuf> {
    let path = root.join(name);
    if let Err(error) = fs::create_dir(&path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The side chat data directory must be a regular directory",
        ));
    }
    Ok(path)
}

fn protocol_path(path: &Path) -> io::Result<&str> {
    path.to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Codex requires a UTF-8 cwd"))
}

fn inherited(command: &Command, key: &str) -> Option<OsString> {
    command
        .as_std()
        .get_envs()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map_or_else(|| env::var_os(key), |(_, value)| value.map(OsStr::to_owned))
        .filter(|value| !value.is_empty())
}

fn codex_home(command: &Command) -> Option<PathBuf> {
    inherited(command, "CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            inherited(command, "USERPROFILE").map(|profile| PathBuf::from(profile).join(".codex"))
        })
}

fn auth_source(command: &Command) -> io::Result<Option<PathBuf>> {
    let source = codex_home(command).map(|home| home.join("auth.json"));
    if let Some(path) = source.filter(|path| path.is_file()) {
        Ok(Some(path))
    } else if AUTH_ENV.iter().any(|key| inherited(command, key).is_some()) {
        Ok(None)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Side chat could not find the existing Codex file login or API credentials",
        ))
    }
}

fn stage_auth(source: &Path, state: &Path) -> io::Result<File> {
    let mut source = File::open(source)?;
    // Codex can read this copy while the run is active. The handle prevents writes and the
    // OS removes the copy when the handle closes, including on abrupt app exit.
    let mut auth = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(state.join("auth.json"))?;
    io::copy(&mut source, &mut auth)?;
    Ok(auth)
}

async fn launch(
    mut command: Command,
    state: &Path,
    cwd: &Path,
    use_auth: bool,
) -> io::Result<Connection> {
    if use_auth && let Some(home) = codex_home(&command) {
        // Preserve the inference endpoint while keeping the original tool configuration isolated.
        let config = ConfigFile::new(home.join("config.toml"));
        if let Some(endpoint) = config.read_section::<String>("openai_base_url")? {
            command.args([
                "-c",
                &format!("openai_base_url={}", serde_json::to_string(&endpoint)?),
            ]);
        }
    }
    let allowed = [
        "SystemRoot",
        "WINDIR",
        "SystemDrive",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ];
    let inherited = allowed
        .into_iter()
        .chain(AUTH_ENV.iter().copied().filter(|_| use_auth))
        .filter_map(|key| inherited(&command, key).map(|value| (key, value)))
        .collect::<Vec<_>>();
    command
        .env_clear()
        .envs(inherited)
        .env("CODEX_HOME", state)
        .current_dir(cwd);
    for key in ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"] {
        command.env(key, cwd);
    }
    command.args([
        "app-server",
        "--listen",
        "stdio://",
        "--strict-config",
        "-c",
        "approval_policy=\"never\"",
        "-c",
        "sandbox_mode=\"read-only\"",
        "-c",
        "project_doc_max_bytes=0",
        "-c",
        "web_search=\"disabled\"",
        "-c",
        "cli_auth_credentials_store=\"file\"",
        "-c",
        "mcp_servers={}",
        "--enable",
        "skip_host_skill_discovery",
    ]);
    for feature in DISABLED_FEATURES.iter().copied().chain([
        "js_repl",
        "request_permissions_tool",
        "in_app_browser",
    ]) {
        command.args(["--disable", feature]);
    }
    let child = command
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    let connection = timeout(CHECK_TIMEOUT, Connection::from_child(child, true))
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "The Windows side chat Codex server did not start",
            )
        })??;
    if connection
        .codex_home
        .as_deref()
        .and_then(|path| open_directory(path, cwd, false).ok())
        .as_deref()
        != Some(state)
    {
        let _ = connection.shutdown().await;
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Codex did not confirm the isolated Windows side chat data directory",
        ));
    }
    Ok(connection)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_auth_is_read_only_to_codex_and_removed_on_close() -> io::Result<()> {
        let fixture = tempfile::tempdir()?;
        let source = fixture.path().join("existing.json");
        fs::write(&source, "fixture credentials")?;
        let state = fixture.path().join("state");
        fs::create_dir(&state)?;
        let auth = stage_auth(&source, &state)?;
        let path = state.join("auth.json");
        assert_eq!(fs::read_to_string(&path)?, "fixture credentials");
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        drop(auth);
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(&source)?, "fixture credentials");
        Ok(())
    }
}
