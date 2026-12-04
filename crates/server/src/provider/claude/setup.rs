//! Install the optional, version-matched Claude bridge in the provider's own environment.
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use ring::digest::{SHA256, digest};
use t3coder_core::http::{Client, Options, Response};
use tokio::time::{sleep, timeout};

use super::{Config, discovery, locate_node, locate_sidecar};

pub(crate) use t3coder_core::provider::claude::SETUP_REQUIRED as REQUIRED;
pub(crate) const INSTALLING: &str = "Installing Claude runtime…";
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Installing,
    Failed(&'static str),
}

const REVISION: &str = "e6229bed300d9af52c6aac9e7aefd9352ebaf19c";
const FILES: &[(&str, &str)] = &[
    (
        "sidecar.mjs",
        "fb25beeec63d9d3a784c8858c5d5bb737fde9cf0186f44bc390c298c92144ae3",
    ),
    (
        "sdk.mjs",
        "c6e0f0c1df499851b5ef5fee493c7d43db414577e4892f88984170eb4185db89",
    ),
    (
        "input.mjs",
        "9ed9c2ae3cf7676329781912218fe69106067fb8f1e78b76fffcc2028fdb08c7",
    ),
    (
        "package.json",
        "0125cb47cae98fd4ae5be8219fa24280d944edbd5135fedf9ab4757df7fd0011",
    ),
    (
        "package-lock.json",
        "f46f573c456bc13d80c40cd66ccdde69c90beb53e8327e561b7707aef29e1f1b",
    ),
];

pub(super) fn installed(root: &Path) -> Option<PathBuf> {
    let dir = root.join(REVISION);
    runtime_complete(&dir).then(|| dir.join("sidecar.mjs"))
}

fn runtime_complete(dir: &Path) -> bool {
    let sdk = dir.join("node_modules/@anthropic-ai/claude-agent-sdk");
    FILES.iter().all(|(name, _)| dir.join(name).is_file())
        && sdk.join("sdk.mjs").is_file()
        && fs::read(sdk.join("package.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|manifest| manifest["version"] == super::protocol::SDK_VERSION)
}

pub(crate) fn needed(config: &Config) -> bool {
    config.sidecar_path.is_none()
        && std::env::current_exe().is_ok_and(|exe| {
            locate_sidecar(config, &exe.with_file_name("resources").join("claude")).is_err()
        })
}

const STORAGE: &str = "Cannot write Claude runtime files. Check disk space and folder permissions.";

struct SetupError {
    advice: &'static str,
    cause: io::Error,
}

impl From<io::Error> for SetupError {
    fn from(cause: io::Error) -> Self {
        Self {
            advice: STORAGE,
            cause,
        }
    }
}

fn explain(advice: &'static str) -> impl FnOnce(io::Error) -> SetupError {
    move |cause| SetupError { advice, cause }
}

fn record(log: &mut File, message: &str) {
    let _ = writeln!(log, "{} {message}", chrono::Utc::now().to_rfc3339());
}

pub(crate) async fn install(config: &Config, root: &Path) -> Result<(), &'static str> {
    fs::create_dir_all(root).map_err(|_| STORAGE)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("install.lock"))
        .map_err(|_| STORAGE)?;
    // Desktop and Server may share an environment. The OS releases the lock after a crash.
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => sleep(Duration::from_millis(200)).await,
            Err(TryLockError::Error(_)) => return Err(STORAGE),
        }
    }
    if installed(root).is_some() {
        return Ok(());
    }
    let mut log = File::create(root.join("install.log")).map_err(|_| STORAGE)?;
    match prepare(config, root, &mut log).await {
        Ok(()) => {
            record(&mut log, "Claude runtime installed");
            Ok(())
        }
        Err(error) => {
            record(&mut log, &format!("{} {}", error.advice, error.cause));
            Err(error.advice)
        }
    }
}

async fn prepare(config: &Config, root: &Path, log: &mut File) -> Result<(), SetupError> {
    record(log, "Checking Claude CLI and npm");
    let configured = config
        .claude_path
        .as_ref()
        .map(std::path::absolute)
        .transpose()?;
    let cli = discovery::resolve(
        configured.as_deref().unwrap_or(Path::new("claude")),
        None,
        &["exe", "cmd", "bat", "ps1"],
    )
    .await
    .map_err(explain(
        "Install Claude Code or correct its binary path, then retry.",
    ))?;
    #[cfg(windows)]
    super::sdk_executable(&cli.program)
        .map_err(explain("Correct the Claude CLI path and retry."))?;
    let mut npm = discovery::resolve(Path::new("npm"), Some(&cli.path), &["exe", "cmd"])
        .await
        .map_err(explain("Install Node.js with npm, then retry."))?;
    let stage = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(root)?;
    record(log, "Downloading and verifying the bridge");
    download(stage.path()).await.map_err(explain(
        "Could not download the Claude runtime. Check your connection and retry.",
    ))?;
    let node = locate_node(
        config,
        &stage.path().join("sidecar.mjs"),
        stage.path(),
        &mut npm,
    )
    .await
    .map_err(explain("Install a compatible Node.js version, then retry."))?;

    record(log, "Installing locked SDK dependencies with npm ci");
    let mut cmd = npm_command(&npm, &node)?;
    cmd.current_dir(stage.path())
        .env("npm_config_logs_dir", root.join("npm-logs"))
        .args([
            "ci",
            "--omit=dev",
            "--omit=optional",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(explain(
        "Could not start npm. Check your Node.js installation.",
    ))?;
    match timeout(Duration::from_secs(180), child.wait()).await {
        Ok(result) => {
            let status = result?;
            if !status.success() {
                return Err(SetupError {
                    advice: "npm could not install the Claude runtime. Check the npm registry and retry.",
                    cause: io::Error::other(format!("{status}; see npm-logs")),
                });
            }
        }
        Err(error) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(SetupError {
                advice: "Claude runtime installation timed out. Check your connection and retry.",
                cause: io::Error::new(io::ErrorKind::TimedOut, error),
            });
        }
    }
    if !runtime_complete(stage.path()) {
        return Err(SetupError {
            advice: "The Claude runtime is incomplete. Retry setup.",
            cause: io::Error::other("Missing bridge files or expected SDK version"),
        });
    }
    let target = root.join(REVISION);
    if target.exists() {
        // Only retire an incomplete revision after its replacement is ready.
        let retired = tempfile::tempdir_in(root)?;
        fs::rename(&target, retired.path().join("old"))?;
    }
    fs::rename(stage.path(), target)?;
    Ok(())
}

fn npm_command(npm: &discovery::Executable, node: &Path) -> io::Result<tokio::process::Command> {
    use crate::provider::codex::command::configured;
    // Prefer the JS entry so timeout kills npm itself and an explicit node_path is honored.
    let sibling = npm
        .program
        .with_file_name("node_modules/npm/bin/npm-cli.js");
    let entry = [Some(sibling), fs::canonicalize(&npm.program).ok()]
        .into_iter()
        .flatten()
        .find(|file| file.is_file() && file.file_name().is_some_and(|name| name == "npm-cli.js"));
    let mut cmd = if let Some(entry) = entry {
        let mut cmd = configured(node.as_os_str())?;
        cmd.arg(entry);
        cmd
    } else {
        let mut cmd = configured(npm.program.as_os_str())?;
        if let Some(dir) = node.parent() {
            let path = std::env::join_paths(
                std::iter::once(dir.to_owned()).chain(std::env::split_paths(&npm.path)),
            )
            .map_err(io::Error::other)?;
            cmd.env("PATH", path);
        }
        cmd
    };
    npm.apply(&mut cmd);
    Ok(cmd)
}

async fn download(dir: &Path) -> io::Result<()> {
    let client = Client::new(Options {
        https_only: true,
        follow_redirects: true,
        use_env_proxy: true,
        timeout: Some(Duration::from_secs(30)),
        ..Default::default()
    })?;
    for &(name, checksum) in FILES {
        let url = format!(
            "https://raw.githubusercontent.com/un4gt/ice-code/{REVISION}/crates/server/src/provider/claude/sidecar/{name}"
        );
        let mut response = client
            .get(url)
            .send()
            .await
            .and_then(Response::error_for_status)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > 256 * 1024 {
                return Err(io::Error::other(format!("{name} exceeds download limit")));
            }
            bytes.extend_from_slice(&chunk);
        }
        let hash: String = digest(&SHA256, &bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if hash != checksum {
            return Err(io::Error::other(format!(
                "{name} failed SHA-256 verification"
            )));
        }
        tokio::fs::write(dir.join(name), bytes).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_cli_fails_before_download_and_releases_install_lock() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("runtime");
        let config = Config {
            claude_path: Some(dir.path().join("missing-cli")),
            ..Config::default()
        };
        for _ in 0..2 {
            let reason = install(&config, &root).await.expect_err("missing CLI");
            assert_eq!(
                reason,
                "Install Claude Code or correct its binary path, then retry."
            );
            let log = fs::read_to_string(root.join("install.log"))?;
            assert!(log.contains("missing-cli"));
            assert!(!log.contains("Downloading"));
            assert!(installed(&root).is_none());
        }
        Ok(())
    }

    #[tokio::test]
    #[ignore = "downloads the locked Claude runtime and needs Node and npm"]
    async fn concurrent_install_then_probe_with_fixture_cli() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("Claude runtime");
        let config = Config {
            managed_runtime: Some(root.clone()),
            claude_path: Some(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("src/provider/claude/fixtures/cli.mjs"),
            ),
            ..Config::default()
        };
        fs::create_dir_all(root.join(REVISION))?;
        fs::write(
            root.join(REVISION).join("sidecar.mjs"),
            "// partial install",
        )?;
        assert!(installed(&root).is_none());
        let (first, second) = tokio::join!(install(&config, &root), install(&config, &root));
        first.and(second).map_err(|reason| {
            io::Error::other(format!(
                "{reason} {}",
                fs::read_to_string(root.join("install.log")).unwrap_or_default()
            ))
        })?;
        assert_eq!(
            locate_sidecar(&config, dir.path())?,
            root.join(REVISION).join("sidecar.mjs")
        );
        let mut runtime = super::super::ProviderRuntime::default();
        let models = super::super::Claude::probe(&config, dir.path(), &mut runtime).await?;
        assert_eq!(runtime.version.as_deref(), Some("2.1.321"));
        assert!(!models.is_empty());
        Ok(())
    }
}
