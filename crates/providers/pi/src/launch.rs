use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use ice::provider::ProviderRuntime;
use ice_provider::{command, discovery};
use serde::Deserialize;
use tokio::{process::Command, time::timeout};

use super::rpc::Rpc;

#[derive(Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    #[serde(skip)]
    pub mcp_servers: BTreeMap<String, serde_json::Value>,
    #[serde(skip)]
    pub orchestration_instructions: Option<String>,
    #[serde(skip)]
    pub settings: ice::provider::instance::Settings,
    pub binary_path: PathBuf,
    pub launch_args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub agent_dir: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mcp_servers: Default::default(),
            orchestration_instructions: None,
            settings: Default::default(),
            binary_path: PathBuf::from("pi"),
            launch_args: Vec::new(),
            env: BTreeMap::new(),
            agent_dir: None,
        }
    }
}

impl Config {
    pub(super) async fn start(
        &self,
        cwd: &Path,
        session_dir: Option<&Path>,
        mut runtime: Option<&mut ProviderRuntime>,
    ) -> io::Result<Rpc> {
        validate_args(&self.launch_args)?;
        let path = self
            .env
            .iter()
            .find(|(key, _)| {
                if cfg!(windows) {
                    key.eq_ignore_ascii_case("PATH")
                } else {
                    key.as_str() == "PATH"
                }
            })
            .map(|(_, path)| path.as_ref());
        let pathext = self
            .env
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("PATHEXT"))
            .map(|(_, value)| value.as_str());
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut located =
            discovery::resolve_with_extensions(&self.binary_path, path, &["exe", "cmd"], pathext)
                .await?;
        if let Some(report) = runtime.as_deref_mut() {
            located.report(report);
        }
        #[cfg(windows)]
        let (program, entry) = windows::resolve(&mut located).await?;
        #[cfg(not(windows))]
        let (program, entry) = (located.program.clone(), None::<PathBuf>);
        if let Some(report) = runtime.as_deref_mut() {
            report.resolved_path = Some(entry.as_ref().unwrap_or(&program).clone());
        }
        let make_command = || -> io::Result<Command> {
            let mut command = command::configured(program.as_os_str())?;
            located.apply(&mut command);
            if let Some(entry) = &entry {
                command.arg(entry);
            }
            command
                .current_dir(cwd)
                .envs(&self.env)
                .env("PATH", &located.path);
            discovery::apply_environment(&self.settings, &mut command)?;
            if let Some(dir) = &self.agent_dir {
                command.env("PI_CODING_AGENT_DIR", std::path::absolute(dir)?);
            }
            Ok(command)
        };
        let mut command = make_command()?;
        command.args(&self.launch_args).args(["--mode", "rpc"]);
        if let Some(session_dir) = session_dir {
            command.arg("--session-dir").arg(session_dir);
        } else {
            command.args(["--offline", "--no-session"]);
        }
        let Some(runtime) = runtime else {
            return Rpc::spawn(&mut command).await;
        };
        let mut version = make_command()?;
        version
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let (output, rpc) = tokio::join!(
            timeout(std::time::Duration::from_secs(10), version.output()),
            Rpc::spawn(&mut command),
        );
        // Launchers may print a banner or write their version to stderr.
        if let Ok(Ok(output)) = output
            && output.status.success()
            && let Some(number) = output
                .stdout
                .split(|b| *b == b'\n')
                .chain(output.stderr.split(|b| *b == b'\n'))
                .find_map(parse_version)
        {
            runtime.version = Some(number.to_string());
            if number < semver::Version::new(1, 6, 1) {
                if let Ok(mut rpc) = rpc {
                    let _ = rpc.shutdown().await;
                }
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Pi RPC requires Pi 1.6.1 or newer",
                ));
            }
        }
        rpc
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

fn parse_version(line: &[u8]) -> Option<semver::Version> {
    std::str::from_utf8(line)
        .ok()?
        .split_whitespace()
        .find_map(|word| semver::Version::parse(word.trim_start_matches('v')).ok())
}

#[cfg(windows)]
mod windows {
    use std::{fs::File, io::Read};

    use super::*;

    pub(super) async fn resolve(
        located: &mut discovery::Executable,
    ) -> io::Result<(PathBuf, Option<PathBuf>)> {
        let program = &located.program;
        if program
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"))
        {
            let directory = program
                .parent()
                .ok_or_else(|| io::Error::other("Invalid Pi shim path"))?;
            let mut shim = String::new();
            File::open(program)?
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
            let modules = directory.join("node_modules");
            let node = located
                .node_for_package(
                    &script,
                    &modules,
                    adjacent_node.is_file().then_some(adjacent_node),
                )
                .await?;
            return Ok((node, Some(script)));
        }
        if program
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            Ok((program.to_owned(), None))
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Use a Windows Pi executable or npm .cmd shim",
            ))
        }
    }
}
