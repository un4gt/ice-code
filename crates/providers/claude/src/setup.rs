//! Install the optional, version-matched Claude bridge in the provider's own environment.
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::LazyLock,
    time::Duration,
};

use ring::digest::{Context, SHA256};
use tokio::time::{sleep, timeout};

use super::{Config, Sidecar, discovery, locate_node, locate_sidecar};

pub use ice::provider::claude::SETUP_REQUIRED as REQUIRED;
pub const INSTALLING: &str = "Installing Claude runtime…";
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Installing,
    Failed(&'static str),
}

// Old hosts installed the same locked SDK under the source commit ID.
const LEGACY_RUNTIME: &str = "e6229bed300d9af52c6aac9e7aefd9352ebaf19c";
const PACKAGE: (&str, &str) = ("package.json", include_str!("sidecar/package.json"));
const MANIFESTS: &[(&str, &str)] = &[
    PACKAGE,
    (
        "package-lock.json",
        include_str!("sidecar/package-lock.json"),
    ),
];
const BRIDGE: &[(&str, &str)] = &[
    PACKAGE,
    ("sidecar.mjs", include_str!("sidecar/sidecar.mjs")),
    ("sdk.mjs", include_str!("sidecar/sdk.mjs")),
    ("input.mjs", include_str!("sidecar/input.mjs")),
];

// Keep script updates independent of npm, including when Desktop and Server
// run different builds against the same installation.
static SDK_DIR: LazyLock<String> = LazyLock::new(|| format!("sdk-{}", revision(MANIFESTS)));
static BRIDGE_DIR: LazyLock<String> = LazyLock::new(|| format!("bridge-{}", revision(BRIDGE)));

fn revision(files: &[(&str, &str)]) -> String {
    let mut hash = Context::new(&SHA256);
    for (name, source) in files {
        hash.update(name.as_bytes());
        hash.update(&[0]);
        hash.update(source.replace("\r\n", "\n").as_bytes());
        hash.update(&[0]);
    }
    hash.finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn matches_files(dir: &Path, files: &[(&str, &str)]) -> bool {
    files.iter().all(|(name, source)| {
        fs::read_to_string(dir.join(name)).is_ok_and(|data| data.lines().eq(source.lines()))
    })
}

pub(super) fn write_scripts(dir: &Path) -> io::Result<()> {
    for (name, source) in BRIDGE {
        fs::write(dir.join(name), source)?;
    }
    Ok(())
}

fn sdk_directory(root: &Path) -> Option<PathBuf> {
    [root.join(&*SDK_DIR), root.join(LEGACY_RUNTIME)]
        .into_iter()
        .find(|dir| sdk_ready(dir))
}

fn sdk_ready(dir: &Path) -> bool {
    let sdk = dir.join("node_modules/@anthropic-ai/claude-agent-sdk");
    sdk.join("sdk.mjs").is_file()
        && matches_files(dir, MANIFESTS)
        && fs::read(sdk.join("package.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|manifest| manifest["version"] == super::protocol::SDK_VERSION)
}

fn install_lock(root: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("install.lock"))
}

pub(super) fn installed(root: &Path) -> Option<Sidecar> {
    let sdk = sdk_directory(root)?;
    let target = sdk.join(&*BRIDGE_DIR);
    if matches_files(&target, BRIDGE) {
        return Some(Sidecar::Script(target.join("sidecar.mjs")));
    }
    // Already enabled instances may be probed without going through setup.
    // A busy or read-only SDK still works with a temporary copy of the scripts.
    if let Ok(lock) = install_lock(root)
        && lock.try_lock().is_ok()
        && publish_bridge(&sdk).is_ok()
    {
        return Some(Sidecar::Script(target.join("sidecar.mjs")));
    }
    Some(Sidecar::Embedded {
        sdk_entry: sdk.join("package.json"),
    })
}

fn publish_bridge(sdk: &Path) -> io::Result<()> {
    let target = sdk.join(&*BRIDGE_DIR);
    if matches_files(&target, BRIDGE) {
        return Ok(());
    }
    let stage = tempfile::Builder::new()
        .prefix(".bridge-")
        .tempdir_in(sdk)?;
    write_scripts(stage.path())?;
    if target.exists() {
        let retired = tempfile::tempdir_in(sdk)?;
        fs::rename(&target, retired.path().join("old"))?;
    }
    fs::rename(stage.path(), target)
}

pub fn needed(config: &Config) -> bool {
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

pub async fn install(config: &Config, root: &Path) -> Result<(), &'static str> {
    fs::create_dir_all(root).map_err(|_| STORAGE)?;
    let lock = install_lock(root).map_err(|_| STORAGE)?;
    // Desktop and Server may share an environment. The OS releases the lock after a crash.
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => sleep(Duration::from_millis(200)).await,
            Err(TryLockError::Error(_)) => return Err(STORAGE),
        }
    }
    if let Some(sdk) = sdk_directory(root) {
        return publish_bridge(&sdk).map_err(|_| STORAGE);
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
    record(
        log,
        "Preparing the bundled Claude bridge and dependency lock",
    );
    for (name, source) in MANIFESTS {
        fs::write(stage.path().join(name), source)?;
    }
    let node = locate_node(
        config,
        &stage.path().join("package.json"),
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
    if !sdk_ready(stage.path()) {
        return Err(SetupError {
            advice: "The Claude runtime is incomplete. Retry setup.",
            cause: io::Error::other("Missing dependency files or expected SDK version"),
        });
    }
    publish_bridge(stage.path())?;
    let target = root.join(&*SDK_DIR);
    if target.exists() {
        // Only retire an incomplete revision after its replacement is ready.
        let retired = tempfile::tempdir_in(root)?;
        fs::rename(&target, retired.path().join("old"))?;
    }
    fs::rename(stage.path(), target)?;
    Ok(())
}

fn npm_command(npm: &discovery::Executable, node: &Path) -> io::Result<tokio::process::Command> {
    use ice_provider::command::configured;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_cli_fails_before_npm_and_releases_install_lock() -> io::Result<()> {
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
            assert!(!log.contains("Installing locked SDK"));
            assert!(installed(&root).is_none());
        }
        Ok(())
    }

    #[test]
    fn existing_sdk_upgrades_only_the_bridge_and_keeps_overrides() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let legacy = root.join(LEGACY_RUNTIME);
        let sdk = legacy.join("node_modules/@anthropic-ai/claude-agent-sdk");
        fs::create_dir_all(&sdk)?;
        for (name, source) in MANIFESTS {
            fs::write(legacy.join(name), source.replace("\r\n", "\n"))?;
        }
        fs::write(sdk.join("sdk.mjs"), "// existing SDK")?;
        fs::write(
            sdk.join("package.json"),
            serde_json::json!({"version": super::super::protocol::SDK_VERSION}).to_string(),
        )?;
        let old = legacy.join("sidecar.mjs");
        fs::write(&old, "// old bridge")?;
        let mut config = Config {
            managed_runtime: Some(root.into()),
            sidecar_path: Some(old.clone()),
            ..Config::default()
        };
        let resources = root.join("resources");
        let target = legacy.join(&*BRIDGE_DIR);
        assert_eq!(
            locate_sidecar(&config, &resources)?,
            Sidecar::Script(old.clone())
        );
        assert!(!target.exists());
        config.sidecar_path = None;
        let lock = install_lock(root)?;
        lock.lock()?;
        assert_eq!(
            locate_sidecar(&config, &resources)?,
            Sidecar::Embedded {
                sdk_entry: legacy.join("package.json")
            }
        );
        drop(lock);

        let current = Sidecar::Script(target.join("sidecar.mjs"));
        assert_eq!(locate_sidecar(&config, &resources)?, current);
        assert!(matches_files(&target, BRIDGE));
        fs::write(target.join("sdk.mjs"), "// stale")?;
        assert_eq!(locate_sidecar(&config, &resources)?, current);
        assert!(matches_files(&target, BRIDGE));
        assert_eq!(fs::read_to_string(&old)?, "// old bridge");
        assert_eq!(fs::read_to_string(sdk.join("sdk.mjs"))?, "// existing SDK");
        fs::write(legacy.join("package-lock.json"), "{}")?;
        assert!(installed(root).is_none());
        Ok(())
    }

    #[tokio::test]
    #[ignore = "installs the locked Claude SDK and needs Node and npm"]
    async fn concurrent_install_then_probe_with_fixture_cli() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("Claude runtime");
        let config = Config {
            managed_runtime: Some(root.clone()),
            claude_path: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/fixtures/cli.mjs")),
            ..Config::default()
        };
        let sdk = root.join(&*SDK_DIR);
        fs::create_dir_all(&sdk)?;
        fs::write(sdk.join("sidecar.mjs"), "// partial install")?;
        assert!(installed(&root).is_none());
        let (first, second) = tokio::join!(install(&config, &root), install(&config, &root));
        first.and(second).map_err(|reason| {
            io::Error::other(format!(
                "{reason} {}",
                fs::read_to_string(root.join("install.log")).unwrap_or_default()
            ))
        })?;
        let entry = sdk.join(&*BRIDGE_DIR).join("sidecar.mjs");
        assert_eq!(
            locate_sidecar(&config, dir.path())?,
            Sidecar::Script(entry.clone())
        );
        let mut runtime = ice::provider::ProviderRuntime::default();
        let models = crate::Claude::probe(&config, dir.path(), &mut runtime).await?;
        assert_eq!(runtime.version.as_deref(), Some("2.1.321"));
        assert!(!models.is_empty());
        // Exercise the actual installed files without the host's temporary fallback.
        let status = ice_provider::command::configured(std::ffi::OsStr::new("node"))?
            .arg("--test")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/fixtures/sidecar.test.mjs"))
            .env("ICE_CLAUDE_TEST_SIDECAR", entry)
            .env_remove("ICE_CLAUDE_SDK_ENTRY")
            .status()
            .await?;
        assert!(status.success(), "installed bridge tests failed: {status}");
        Ok(())
    }
}
