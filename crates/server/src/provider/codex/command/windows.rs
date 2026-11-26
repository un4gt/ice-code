use std::{
    env,
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use serde::Deserialize;
use tokio::{process::Command, sync::Mutex, time::timeout};

const PROFILE_TIMEOUT: Duration = Duration::from_secs(5);
const MARKER: &str = "ICE_CODEX_SHELL_ENV=";
const CAPTURE_ENVIRONMENT: &str = r#"
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$codex = Get-Command codex -ErrorAction SilentlyContinue
if ($null -ne $codex -and $codex.CommandType -eq 'Alias') { $codex = $codex.ResolvedCommand }
$environment = @{
    executable = if ($null -ne $codex -and $codex.CommandType -eq 'Application') { $codex.Path }
    path = $env:Path
    userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    machinePath = [Environment]::GetEnvironmentVariable('Path', 'Machine')
    fnmDir = $env:FNM_DIR
    fnmMultishellPath = $env:FNM_MULTISHELL_PATH
    codexHome = $env:CODEX_HOME
    nodeExtraCaCerts = $env:NODE_EXTRA_CA_CERTS
}
'ICE_CODEX_SHELL_ENV=' + ($environment | ConvertTo-Json -Compress)
"#;

static DISCOVERED: Mutex<Option<Located>> = Mutex::const_new(None);

struct Located {
    program: PathBuf,
    paths: Vec<PathBuf>,
    profile: ShellEnvironment,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShellEnvironment {
    executable: Option<PathBuf>,
    path: Option<String>,
    user_path: Option<String>,
    machine_path: Option<String>,
    fnm_dir: Option<String>,
    fnm_multishell_path: Option<String>,
    codex_home: Option<String>,
    node_extra_ca_certs: Option<String>,
}

impl Located {
    fn command(&self) -> io::Result<Command> {
        let mut command = super::new(&self.program);
        let path = env::join_paths(&self.paths).map_err(io::Error::other)?;
        command.env("PATH", path);
        for (name, value) in [
            ("FNM_DIR", &self.profile.fnm_dir),
            ("FNM_MULTISHELL_PATH", &self.profile.fnm_multishell_path),
            ("CODEX_HOME", &self.profile.codex_home),
            ("NODE_EXTRA_CA_CERTS", &self.profile.node_extra_ca_certs),
        ] {
            if name == "CODEX_HOME" && env::var_os(name).is_some_and(|value| !value.is_empty()) {
                continue;
            }
            if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
                command.env(name, value);
            }
        }
        Ok(command)
    }
}

pub(super) async fn resolve() -> io::Result<Command> {
    let inherited = env::var_os("PATH").unwrap_or_default();
    if let Some(program) = find_program(
        env::split_paths(&inherited),
        &["codex.exe", "codex.cmd", "codex.bat"],
    ) {
        return Ok(super::new(&program));
    }

    let mut cached = DISCOVERED.lock().await;
    if let Some(location) = cached
        .as_ref()
        .filter(|location| location.program.is_file())
    {
        return location.command();
    }

    let shells = shells(&inherited);
    for load_profile in [true, false] {
        for shell in &shells {
            if let Some(profile) = capture(shell, load_profile).await
                && let Some(location) = locate(&inherited, profile)
            {
                let command = location.command()?;
                *cached = Some(location);
                return Ok(command);
            }
        }
    }
    if let Some(location) = locate(&inherited, ShellEnvironment::default()) {
        let command = location.command()?;
        *cached = Some(location);
        return Ok(command);
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "Codex was not found in the Windows PATH or PowerShell profile. Install Codex or set ICE_CODEX_BIN to its executable.",
    ))
}

fn capture_paths(profile: &ShellEnvironment, inherited: &OsStr) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for value in [
        profile.path.as_deref().map(OsStr::new),
        Some(inherited),
        profile.machine_path.as_deref().map(OsStr::new),
        profile.user_path.as_deref().map(OsStr::new),
    ]
    .into_iter()
    .flatten()
    {
        for path in env::split_paths(value).filter(|path| path.is_absolute()) {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

fn locate(inherited: &OsStr, profile: ShellEnvironment) -> Option<Located> {
    let mut paths = capture_paths(&profile, inherited);
    for (root, subdirectory) in [
        ("APPDATA", "npm"),
        ("LOCALAPPDATA", r"Programs\nodejs"),
        ("LOCALAPPDATA", r"Volta\bin"),
        ("LOCALAPPDATA", "pnpm"),
        ("USERPROFILE", r".local\bin"),
        ("USERPROFILE", r".bun\bin"),
        ("USERPROFILE", r"scoop\shims"),
        ("ProgramFiles", "nodejs"),
    ] {
        if let Some(directory) = env_directory(root, subdirectory)
            && !paths.contains(&directory)
        {
            paths.push(directory);
        }
    }
    let program = profile
        .executable
        .as_ref()
        .filter(|program| {
            program.is_absolute()
                && program.is_file()
                && program
                    .extension()
                    .and_then(OsStr::to_str)
                    .is_some_and(|extension| {
                        ["exe", "cmd", "bat"]
                            .iter()
                            .any(|supported| extension.eq_ignore_ascii_case(supported))
                    })
        })
        .cloned()
        .or_else(|| {
            find_program(
                paths.iter().cloned(),
                &["codex.exe", "codex.cmd", "codex.bat"],
            )
        })?;
    Some(Located {
        program,
        paths,
        profile,
    })
}

fn shells(path: &OsStr) -> Vec<PathBuf> {
    [
        find_program(env::split_paths(path), &["pwsh.exe"]).or_else(|| {
            env_directory("ProgramFiles", r"PowerShell\7\pwsh.exe").filter(|file| file.is_file())
        }),
        find_program(env::split_paths(path), &["powershell.exe"]).or_else(|| {
            env_directory(
                "SystemRoot",
                r"System32\WindowsPowerShell\v1.0\powershell.exe",
            )
            .filter(|file| file.is_file())
        }),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn find_program(paths: impl Iterator<Item = PathBuf>, names: &[&str]) -> Option<PathBuf> {
    paths.filter(|path| path.is_absolute()).find_map(|path| {
        names
            .iter()
            .map(|name| path.join(name))
            .find(|file| file.is_file())
    })
}

fn env_directory(variable: &str, relative: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env::var_os(variable)?).join(relative);
    path.is_absolute().then_some(path)
}

async fn capture(shell: &Path, load_profile: bool) -> Option<ShellEnvironment> {
    let mut command = super::new(shell);
    command.args(["-NoLogo", "-NonInteractive"]);
    if !load_profile {
        command.arg("-NoProfile");
    }
    let output = timeout(
        PROFILE_TIMEOUT,
        command
            .args(["-Command", CAPTURE_ENVIRONMENT])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str(line.strip_prefix(MARKER)?).ok())
}
