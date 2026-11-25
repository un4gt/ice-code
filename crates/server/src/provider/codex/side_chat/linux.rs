use std::{
    env,
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read},
    os::{fd::AsRawFd, unix::fs::DirBuilderExt},
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use rustix::fs::{self as linux_fs, Dir, FileType, Mode, OFlags, ResolveFlags, openat2};
use serde_json::{Value, json};
use tokio::{process::Command, time::timeout};

use super::{CWD, Connection, thread_params, verify_thread};

const VERSION: &str = "codex-cli 0.170.0";
const BWRAP: &str = "/usr/bin/bwrap";
const PROGRAM: &str = "/ice-codex";
const STATE: &str = "/ice-state";
const CHECK_TIMEOUT: Duration = Duration::from_secs(8);
const DISABLED_FEATURES: &[&str] = &[
    "shell_tool",
    "unified_exec",
    "shell_snapshot",
    "shell_snapshot_v2",
    "apps",
    "plugins",
    "hooks",
    "browser_use",
    "computer_use",
    "view_image",
    "multi_agent",
    "multi_agent_v2",
    "code_mode",
    "code_mode_host",
    "default_mode_request_user_input",
    "goals",
];

pub(in super::super) async fn check(program: &OsStr, data: &Path) -> io::Result<()> {
    if !Path::new(BWRAP).is_file() {
        return Err(unavailable(
            "Side chat requires /usr/bin/bwrap for its read-only workspace mount",
        ));
    }
    let program = native_program(program)?;
    // Verify the runtime without the user's Codex home, login, or project.
    let fixture = tempfile::tempdir()?;
    let state = fixture.path().join("state");
    let workspace = fixture.path().join("project");
    fs::create_dir(&state)?;
    fs::create_dir(&workspace)?;
    fs::write(workspace.join("read.txt"), "ice-side-chat\n")?;
    let output =
        check_output(sandbox(&program, &state, &workspace, None).args([PROGRAM, "--version"]))
            .await?;
    if String::from_utf8_lossy(&output).trim() != VERSION {
        return Err(unavailable(format!(
            "Side chat requires {VERSION} to verify read-only isolation"
        )));
    }
    check_output(sandbox(&program, &state, &workspace, None).args([
        "/bin/sh",
        "-c",
        "test \"$(cat /workspace/read.txt)\" = ice-side-chat && ! touch /workspace/cannot-write",
    ]))
    .await?;

    if read_path(&workspace, Path::new("read.txt"))? != "ice-side-chat\n" {
        return Err(unavailable(
            "Linux could not verify the side chat file reader",
        ));
    }
    let mut connection = timeout(CHECK_TIMEOUT, launch(&program, &state, &workspace, None))
        .await
        .map_err(|_| unavailable("The isolated Codex server did not start"))??;
    let mut params = json!({"ephemeral": true});
    thread_params("thread/start", &mut params);
    let result = timeout(CHECK_TIMEOUT, connection.request("thread/start", params))
        .await
        .map_err(|_| unavailable("Codex did not confirm its sandbox policy in time"))
        .and_then(|reply| reply)
        .and_then(|reply| verify_thread(&reply).map(|_| ()));
    let _ = connection.shutdown().await;
    result.map_err(|error| {
        unavailable(format!(
            "Codex did not pass the read-only side chat check: {error}"
        ))
    })?;
    let _ = auth_file()?;
    let _ = fs::canonicalize(data)?;
    Ok(())
}

pub(in super::super) async fn connect(
    program: &OsStr,
    data: &Path,
    workspace: &Path,
) -> io::Result<Connection> {
    let program = native_program(program)?;
    let workspace = fs::canonicalize(workspace)?;
    let data = fs::canonicalize(data)?;
    if data.starts_with(&workspace) {
        return Err(unavailable(
            "Side chat's data directory must be outside the project",
        ));
    }
    let state = data.join("side-chat-codex");
    if let Err(error) = fs::DirBuilder::new().mode(0o700).create(&state)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error);
    }
    if !fs::symlink_metadata(&state)?.file_type().is_dir() {
        return Err(unavailable(
            "The side chat data directory is not a regular directory",
        ));
    }
    let auth = auth_file()?;
    let output =
        check_output(sandbox(&program, &state, &workspace, None).args([PROGRAM, "--version"]))
            .await?;
    if String::from_utf8_lossy(&output).trim() != VERSION {
        return Err(unavailable(format!(
            "Side chat requires {VERSION} to verify read-only isolation"
        )));
    }
    launch(&program, &state, &workspace, Some(&auth)).await
}

async fn check_output(command: &mut Command) -> io::Result<Vec<u8>> {
    let result = timeout(CHECK_TIMEOUT, command.stderr(Stdio::null()).output())
        .await
        .map_err(|_| unavailable("The Linux read-only sandbox check timed out"))?
        .map_err(|error| {
            unavailable(format!(
                "Could not launch the Linux read-only sandbox: {error}"
            ))
        })?;
    if !result.status.success() {
        return Err(unavailable(
            "Linux could not verify the read-only workspace mount",
        ));
    }
    Ok(result.stdout)
}

async fn launch(
    program: &Path,
    state: &Path,
    workspace: &Path,
    auth: Option<&Path>,
) -> io::Result<Connection> {
    let mut command = sandbox(program, state, workspace, auth);
    command.args([
        PROGRAM,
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
        "projects.\"/workspace\".trust_level=\"untrusted\"",
        "-c",
        "cli_auth_credentials_store=\"file\"",
    ]);
    for feature in DISABLED_FEATURES {
        command.args(["--disable", feature]);
    }
    let child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    Connection::from_child(child, true).await
}

fn sandbox(program: &Path, state: &Path, workspace: &Path, auth: Option<&Path>) -> Command {
    let mut command = Command::new(BWRAP);
    command
        .kill_on_drop(true)
        .args([
            "--unshare-all",
            "--share-net",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
            "--ro-bind",
            "/usr",
            "/usr",
            "--ro-bind",
            "/bin",
            "/bin",
            "--ro-bind",
            "/lib",
            "/lib",
            "--ro-bind-try",
            "/lib64",
            "/lib64",
            "--ro-bind-try",
            "/etc/resolv.conf",
            "/etc/resolv.conf",
            "--ro-bind-try",
            "/etc/ssl/certs",
            "/etc/ssl/certs",
            "--ro-bind",
        ])
        .arg(program)
        .args([PROGRAM, "--ro-bind"])
        .arg(workspace)
        .args([CWD, "--bind"])
        .arg(state)
        .arg(STATE);
    if let Some(auth) = auth {
        command
            .arg("--ro-bind")
            .arg(auth)
            .arg("/ice-state/auth.json");
    }
    command.args([
        "--tmpfs",
        "/tmp",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/ice-home",
        "--setenv",
        "HOME",
        "/ice-home",
        "--setenv",
        "CODEX_HOME",
        STATE,
        "--setenv",
        "PATH",
        "/usr/bin:/bin",
        "--chdir",
        "/ice-home",
        "--",
    ]);
    command
}

fn native_program(program: &OsStr) -> io::Result<PathBuf> {
    let path = Path::new(program);
    let executable = if path.components().count() == 1 {
        env::var_os("PATH")
            .into_iter()
            .flat_map(|paths| {
                env::split_paths(&paths)
                    .map(|dir| dir.join(path))
                    .collect::<Vec<_>>()
            })
            .find(|candidate| candidate.is_file())
            .unwrap_or_else(|| path.to_owned())
    } else {
        path.to_owned()
    };
    let executable = fs::canonicalize(executable).map_err(|error| {
        unavailable(format!(
            "Could not find the native Codex executable: {error}"
        ))
    })?;
    let mut signature = [0; 4];
    if File::open(&executable)?.read_exact(&mut signature).is_err() || &signature != b"\x7fELF" {
        return Err(unavailable(
            "Side chat needs a native Codex executable. Point ICE_CODEX_BIN at the Codex binary",
        ));
    }
    Ok(executable)
}

fn auth_file() -> io::Result<PathBuf> {
    let home = env::var_os("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex")))
        .ok_or_else(|| unavailable("Side chat needs a file-backed Codex login"))?;
    fs::canonicalize(home.join("auth.json"))
        .ok()
        .filter(|path| path.is_file())
        .ok_or_else(|| {
            unavailable("Side chat needs a file-backed Codex login to open in isolation")
        })
}

pub(in super::super) async fn read(workspace: &Path, arguments: &Value) -> io::Result<String> {
    let path = arguments["path"].as_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a relative file or directory path",
        )
    })?;
    let path = Path::new(path);
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a relative workspace path",
        ));
    }
    let workspace = workspace.to_owned();
    let path = if path.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        path.to_owned()
    };
    tokio::task::spawn_blocking(move || read_path(&workspace, &path))
        .await
        .map_err(io::Error::other)?
}

fn read_path(workspace: &Path, path: &Path) -> io::Result<String> {
    const MAX_BYTES: usize = 16 * 1024;
    const MAX_ENTRIES: usize = 80;
    let root = openat2(
        linux_fs::CWD,
        workspace,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?;
    let fd = openat2(
        root,
        path,
        OFlags::PATH | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )?;
    let descriptor = format!("/proc/self/fd/{}", fd.as_raw_fd());
    let kind = FileType::from_raw_mode(linux_fs::fstat(&fd)?.st_mode);
    if kind == FileType::Directory {
        let directory = File::open(&descriptor)?;
        let mut entries = Vec::new();
        for entry in Dir::read_from(&directory)?.take(MAX_ENTRIES + 3) {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy();
            if name == "." || name == ".." {
                continue;
            }
            let suffix = if entry.file_type() == FileType::Directory {
                "/"
            } else {
                ""
            };
            entries.push(format!("{name}{suffix}"));
        }
        entries.sort_unstable();
        if entries.len() > MAX_ENTRIES {
            entries.truncate(MAX_ENTRIES);
            entries.push("[More entries omitted]".into());
        }
        return Ok(entries.join("\n"));
    }
    if kind != FileType::RegularFile {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a regular file",
        ));
    }
    let mut bytes = Vec::new();
    File::open(descriptor)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let truncated = bytes.len() > MAX_BYTES;
    bytes.truncate(MAX_BYTES);
    if bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a UTF-8 text file",
        ));
    }
    let mut text = match std::str::from_utf8(&bytes) {
        Ok(text) => text.to_owned(),
        Err(error) if truncated && error.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()
        }
        Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidData, error)),
    };
    if truncated {
        text.push_str("\n[Content truncated]");
    }
    Ok(text)
}

fn unavailable(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}
