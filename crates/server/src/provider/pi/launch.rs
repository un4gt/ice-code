use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use tokio::{process::Command, time::timeout};

use super::rpc::{COMMAND_TIMEOUT, Rpc, timed_out};

#[derive(Clone, Deserialize)]
#[serde(default)]
pub(crate) struct Config {
    pub(crate) binary_path: PathBuf,
    pub(crate) launch_args: Vec<String>,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) agent_dir: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            binary_path: PathBuf::from("pi"),
            launch_args: Vec::new(),
            env: BTreeMap::new(),
            agent_dir: None,
        }
    }
}

impl Config {
    pub(super) async fn start(&self, cwd: &Path, session_dir: Option<&Path>) -> io::Result<Rpc> {
        validate_args(&self.launch_args)?;
        let mut version = Rpc::spawn(self.command(cwd).await?.arg("--version")).await?;
        let result = timeout(COMMAND_TIMEOUT, async {
            let line = version
                .line()
                .await?
                .ok_or_else(|| io::Error::other("Pi did not report its version"))?;
            // Drain through exit so a wrapper that prints a version and hangs still times out.
            while version.line().await?.is_some() {}
            check_version(&line)
        })
        .await;
        let closed = version.shutdown().await;
        result.map_err(|_| timed_out("--version"))??;
        closed?;

        let mut command = self.command(cwd).await?;
        command.args(&self.launch_args).args(["--mode", "rpc"]);
        if let Some(session_dir) = session_dir {
            command.arg("--session-dir").arg(session_dir);
        } else {
            command.args(["--offline", "--no-session"]);
        }
        Rpc::spawn(&mut command).await
    }

    async fn command(&self, cwd: &Path) -> io::Result<Command> {
        if self.binary_path.as_os_str().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Pi binary path is empty",
            ));
        }
        #[cfg(windows)]
        let (program, entry) = windows::resolve(self)?;
        #[cfg(not(windows))]
        let program = &self.binary_path;
        let mut command = super::super::codex::command::resolve(program.as_os_str()).await?;
        #[cfg(windows)]
        if let Some(entry) = entry {
            command.arg(entry);
        }
        command.current_dir(cwd).envs(&self.env);
        if let Some(dir) = &self.agent_dir {
            command.env("PI_CODING_AGENT_DIR", std::path::absolute(dir)?);
        }
        Ok(command)
    }
}

fn validate_args(args: &[String]) -> io::Result<()> {
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--provider"
            | "--model"
            | "--models"
            | "--thinking"
            | "--api-key"
            | "--tools"
            | "-t"
            | "--exclude-tools"
            | "-xt"
            | "--extension"
            | "-e"
            | "--skill"
            | "--prompt-template"
            | "--system-prompt"
            | "--append-system-prompt" => {
                if !args.next().is_some_and(|value| {
                    !value.is_empty() && !value.starts_with('-') && !value.contains('\0')
                }) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "A Pi launch option is missing its value",
                    ));
                }
            }
            "--no-tools"
            | "-nt"
            | "--no-builtin-tools"
            | "-nbt"
            | "--no-extensions"
            | "-ne"
            | "--no-skills"
            | "-ns"
            | "--no-mcp"
            | "--no-context-files"
            | "-nc"
            | "--no-prompt-templates"
            | "-np"
            | "--approve"
            | "-a"
            | "--no-approve"
            | "-na"
            | "--offline" => {}
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Unsupported Pi launch option",
                ));
            }
        }
    }
    Ok(())
}

fn check_version(line: &[u8]) -> io::Result<()> {
    let version = std::str::from_utf8(line)
        .ok()
        .map(str::trim)
        .unwrap_or_default();
    let version = version.strip_prefix('v').unwrap_or(version);
    let version = version
        .split_once('+')
        .map_or(version, |(version, _)| version);
    let mut parts = version.split('.').map(str::parse::<u64>);
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None)
            if (major, minor, patch) >= (1, 6, 1) =>
        {
            Ok(())
        }
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Pi RPC requires Pi 1.6.1 or newer",
        )),
    }
}

#[cfg(windows)]
mod windows {
    use std::{env, ffi::OsStr, fs::File, io::Read};

    use super::*;

    pub(super) fn resolve(config: &Config) -> io::Result<(PathBuf, Option<PathBuf>)> {
        let path = config
            .env
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
            .map(|(_, value)| value.into())
            .or_else(|| env::var_os("PATH"))
            .unwrap_or_default();
        let binary = &config.binary_path;
        let program = if binary
            .parent()
            .is_some_and(|dir| !dir.as_os_str().is_empty())
        {
            std::path::absolute(binary)?
        } else {
            find(&path, binary, &["exe", "cmd"]).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Pi was not found in PATH")
            })?
        };
        if program
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"))
        {
            let directory = program
                .parent()
                .ok_or_else(|| io::Error::other("Invalid Pi shim path"))?;
            let mut shim = String::new();
            File::open(&program)?
                .take(64 * 1024)
                .read_to_string(&mut shim)?;
            let script = shim
                .lines()
                .filter_map(|line| {
                    let line = line.trim_end().strip_suffix(" %*")?;
                    let (_, script) = line.rsplit_once("\"%dp0%\\")?;
                    let script = Path::new(script.strip_suffix('"')?);
                    (script
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
                        && script.starts_with("node_modules")
                        && script
                            .components()
                            .all(|part| matches!(part, std::path::Component::Normal(_))))
                    .then(|| directory.join(script))
                })
                .find(|script| script.is_file())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Pi .cmd is not a supported npm shim",
                    )
                })?;
            let adjacent_node = directory.join("node.exe");
            let node = if adjacent_node.is_file() {
                adjacent_node
            } else {
                find(&path, Path::new("node.exe"), &[]).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        "Node.js was not found for the Pi npm shim",
                    )
                })?
            };
            return Ok((node, Some(script)));
        }
        if program
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            Ok((program, None))
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Use a Windows Pi executable or npm .cmd shim",
            ))
        }
    }

    fn find(path: &OsStr, binary: &Path, extensions: &[&str]) -> Option<PathBuf> {
        for directory in env::split_paths(path) {
            let candidate = directory.join(binary);
            if binary.extension().is_some() {
                if candidate.is_file() {
                    return std::path::absolute(candidate).ok();
                }
            } else {
                for extension in extensions {
                    let candidate = candidate.with_extension(extension);
                    if candidate.is_file() {
                        return std::path::absolute(candidate).ok();
                    }
                }
            }
        }
        None
    }
}
