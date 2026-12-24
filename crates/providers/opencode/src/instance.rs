use std::{
    collections::HashSet,
    fs::{File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use ice::orchestration::{ModelSpeed, ProviderModel};
use ring::rand::{SecureRandom, SystemRandom};
use semver::Version;
use serde::Deserialize;
use tokio::time::{sleep, timeout};

use super::{
    OpenCode,
    api::{Api, protocol},
    models::{ModelInfo, ModelRef, Models},
    process::{self, Process, STARTUP_TIMEOUT},
};

const CATALOG_ATTEMPTS: usize = 8;

/// The owner is shared by all checkouts of one provider instance.
/// A separate instance ID gets a separate database and process.
pub struct Instance {
    pub(super) api: Api,
    version: String,
    process: Process,
    sessions: Arc<Mutex<HashSet<String>>>,
    recent_catalog: Mutex<Option<(PathBuf, std::time::Instant, Arc<Models>)>>,
}

pub(super) struct SessionLease {
    pub(super) id: String,
    sessions: Arc<Mutex<HashSet<String>>>,
}

impl Drop for SessionLease {
    fn drop(&mut self) {
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.remove(&self.id);
        }
    }
}

#[derive(Deserialize)]
struct Ready {
    url: String,
}

#[derive(Deserialize)]
struct ServerInfo {
    version: String,
    // Part of the v2 response shape. The launcher and server need not be the same process.
    #[serde(rename = "pid")]
    _pid: u32,
}

#[derive(Deserialize)]
pub(super) struct Location {
    pub(super) directory: PathBuf,
}

#[derive(Deserialize)]
struct Located<T> {
    location: Location,
    data: T,
}

impl Instance {
    pub async fn start(
        executable: &ice_provider::discovery::Executable,
        cwd: &Path,
        userdata: &Path,
        instance_id: &str,
    ) -> io::Result<Arc<Self>> {
        let cwd = canonical_directory(cwd).await?;
        if instance_id.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Missing OpenCode instance ID",
            ));
        }
        let data = super::data_directory(&std::path::absolute(userdata)?, instance_id);
        tokio::fs::create_dir_all(&data).await?;
        let lock = lock_instance(&data)?;
        verify_cli(executable, &cwd, &data).await?;

        let mut secret = [0u8; 32];
        SystemRandom::new()
            .fill(&mut secret)
            .map_err(|_| io::Error::other("Could not generate the OpenCode server password"))?;
        let password: String = secret.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut command = process::launch_command(executable, &cwd, &data)?;
        command
            .args(["serve", "--stdio", "--hostname", "127.0.0.1", "--port", "0"])
            .env("OPENCODE_PASSWORD", &password);
        let (process, ready) = Process::spawn(&mut command, Some(lock))?;
        Self::connect(process, ready, password).await
    }

    pub(super) async fn connect(
        process: Process,
        ready: tokio::sync::oneshot::Receiver<io::Result<String>>,
        password: String,
    ) -> io::Result<Arc<Self>> {
        let (api, version) = match handshake(ready, password).await {
            Ok(connection) => connection,
            Err(error) => {
                let cleanup = process.shutdown().await;
                return Err(cleanup.err().unwrap_or(error));
            }
        };
        Ok(Arc::new(Self {
            api,
            version,
            process,
            sessions: Arc::default(),
            recent_catalog: Mutex::default(),
        }))
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    /// Create a connection scoped to a checked-out directory. Shutdown on that
    /// connection releases its session without stopping this owner.
    pub async fn attach(self: &Arc<Self>, cwd: &Path) -> io::Result<OpenCode> {
        let directory = self.resolve_location(cwd).await?;
        Ok(OpenCode::attached(self.clone(), directory))
    }

    pub async fn inventory(&self, cwd: &Path) -> io::Result<ice::provider::inventory::Inventory> {
        use ice::provider::inventory::{Inventory, Skill};
        let directory = self.resolve_location(cwd).await?;
        let directory_arg = wire_path(&directory)?;
        let mut inventory = Inventory::default();
        inventory.compact();
        for endpoint in ["command", "skill"] {
            let reply: Located<Vec<serde_json::Value>> = Api::json(
                self.api
                    .get(&[endpoint])
                    .query(&[("location[directory]", &directory_arg)]),
            )
            .await?;
            verify_location(&directory, &reply.location).await?;
            for item in reply.data {
                let Some(name) = item["name"].as_str() else {
                    continue;
                };
                if endpoint == "command" {
                    if item["source"] != "skill" {
                        inventory.add_command(
                            name,
                            item["description"].as_str().unwrap_or_default(),
                            None,
                        );
                    }
                } else if let Some(path) = item["path"].as_str() {
                    inventory.skills.push(Skill {
                        scope: item["scope"].as_str().map(str::to_owned),
                        name: item["id"].as_str().unwrap_or(name).into(),
                        display_name: Some(name.into()),
                        path: path.into(),
                        enabled: true,
                        description: item["description"].as_str().map(str::to_owned),
                        short_description: None,
                        user_invocable: None,
                    });
                }
            }
        }
        Ok(inventory)
    }

    async fn enabled_models(&self, directory: &Path) -> io::Result<Arc<Models>> {
        let directory_arg = wire_path(directory)?;
        let mut models = Vec::new();
        for attempt in 0..CATALOG_ATTEMPTS {
            let request = self
                .api
                .get(&["model"])
                .query(&[("location[directory]", &directory_arg)]);
            let catalog: Located<Vec<ModelInfo>> = Api::json(request).await?;
            verify_location(directory, &catalog.location).await?;
            models = catalog
                .data
                .into_iter()
                .filter(|model| model.enabled)
                .collect();
            if !models.is_empty() || attempt + 1 == CATALOG_ATTEMPTS {
                break;
            }
            sleep(Duration::from_millis(500)).await;
        }
        let models = Arc::new(Models::new(models));
        if let Ok(mut recent) = self.recent_catalog.lock() {
            *recent = Some((
                directory.to_owned(),
                std::time::Instant::now(),
                models.clone(),
            ));
        }
        Ok(models)
    }

    pub(super) async fn context_window(&self, directory: &Path, model: &ModelRef) -> Option<u64> {
        // Reuse the catalog used to select the speed route, including its
        // actual provider/model ID. Never reuse limits across directories.
        if let Ok(recent) = self.recent_catalog.lock()
            && let Some((path, time, models)) = recent.as_ref()
            && path == directory
            && time.elapsed() < Duration::from_secs(60)
        {
            return models.window(model);
        }
        timeout(Duration::from_millis(800), self.enabled_models(directory))
            .await
            .ok()?
            .ok()?
            .window(model)
    }

    pub async fn catalog(&self, cwd: &Path) -> io::Result<Vec<ProviderModel>> {
        let directory = self.resolve_location(cwd).await?;
        let models = self.enabled_models(&directory).await?;
        if models.is_empty() {
            return Ok(Vec::new());
        }
        let default = self.default_model(&directory).await?;
        Ok(models.catalog(default.as_ref()))
    }

    pub(super) async fn apply_speed(
        &self,
        directory: &Path,
        model: &mut ModelRef,
        speed: Option<ModelSpeed>,
    ) -> io::Result<()> {
        match speed {
            Some(speed) => self
                .enabled_models(directory)
                .await?
                .set_speed(model, speed),
            None => {
                if let Some(default) = self.default_model(directory).await?
                    && model.is_other_model_in_same_provider(&default)
                {
                    self.enabled_models(directory)
                        .await?
                        .inherit_default(model, &default)?;
                }
                Ok(())
            }
        }
    }

    pub async fn shutdown(&self) -> io::Result<()> {
        self.process.shutdown().await
    }

    pub fn is_running(&self) -> bool {
        !self.process.exited()
    }

    pub(super) fn bind(&self, id: String) -> io::Result<SessionLease> {
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| io::Error::other("OpenCode session lock failed"))?;
        if !sessions.insert(id.clone()) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "OpenCode session is already connected",
            ));
        }
        Ok(SessionLease {
            id,
            sessions: self.sessions.clone(),
        })
    }

    pub(super) async fn default_model(&self, directory: &Path) -> io::Result<Option<ModelRef>> {
        let directory_arg = wire_path(directory)?;
        let request = self
            .api
            .get(&["model", "default"])
            .query(&[("location[directory]", directory_arg)]);
        let default: Located<Option<ModelRef>> = Api::json(request).await?;
        verify_location(directory, &default.location).await?;
        Ok(default.data)
    }

    async fn resolve_location(&self, cwd: &Path) -> io::Result<PathBuf> {
        let directory = canonical_directory(cwd).await?;
        let request = self
            .api
            .get(&["location"])
            .query(&[("location[directory]", wire_path(&directory)?)]);
        let location: Location = Api::json(request).await?;
        verify_location(&directory, &location).await?;
        Ok(directory)
    }
}

fn lock_instance(data: &Path) -> io::Result<File> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data.join("instance.lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(TryLockError::WouldBlock) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "OpenCode instance is already running. Attach through its existing owner.",
        )),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn supported_version(line: &str) -> io::Result<String> {
    let value = line.trim();
    let value = value.strip_prefix("opencode ").unwrap_or(value);
    let value = value.strip_prefix('v').unwrap_or(value);
    let version = Version::parse(value)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Unrecognized OpenCode version"))?;
    if version.major != 2 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "Detected OpenCode {version}. Ice Code requires OpenCode 2.x with the v2 session API."
            ),
        ));
    }
    Ok(version.to_string())
}

async fn verify_cli(
    executable: &ice_provider::discovery::Executable,
    cwd: &Path,
    data: &Path,
) -> io::Result<()> {
    let mut command = process::launch_command(executable, cwd, data)?;
    let (process, line) = Process::spawn(command.arg("--version"), None)?;
    let result = timeout(STARTUP_TIMEOUT, async {
        let line = process::startup_line(line).await?;
        let status = process.wait().await?;
        if !status.success() {
            return Err(io::Error::other(format!(
                "OpenCode --version exited with {status}"
            )));
        }
        supported_version(&line)
    })
    .await;
    match result {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(error)) => {
            process.shutdown().await?;
            Err(error)
        }
        Err(_) => {
            process.shutdown().await?;
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "OpenCode --version timed out",
            ))
        }
    }
}

async fn handshake(
    ready: tokio::sync::oneshot::Receiver<io::Result<String>>,
    password: String,
) -> io::Result<(Api, String)> {
    let line = process::startup_line(ready).await?;
    let ready: Ready =
        serde_json::from_str(&line).map_err(|_| protocol("Invalid OpenCode readiness JSON"))?;
    let api = Api::new(&ready.url, password)?;
    let info: ServerInfo = Api::json(api.get(&["info"])).await?;
    Ok((api, supported_version(&info.version)?))
}

pub(super) async fn canonical_directory(path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "OpenCode requires an absolute working directory",
        ));
    }
    let path = tokio::fs::canonicalize(path).await?;
    if !tokio::fs::metadata(&path).await?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "OpenCode location is not a directory",
        ));
    }
    Ok(path)
}

pub(super) async fn verify_location(directory: &Path, location: &Location) -> io::Result<()> {
    if canonical_directory(&location.directory).await? != directory {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "OpenCode session or response belongs to a different working directory",
        ));
    }
    Ok(())
}

pub(super) fn wire_path(path: &Path) -> io::Result<String> {
    let path = path.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "OpenCode paths must be valid UTF-8",
        )
    })?;
    #[cfg(windows)]
    {
        if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
            return Ok(format!(r"\\{unc}"));
        }
        if let Some(disk) = path.strip_prefix(r"\\?\") {
            return Ok(disk.into());
        }
    }
    Ok(path.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_version_requires_v2_without_pinning_a_minor_release() -> io::Result<()> {
        assert_eq!(supported_version("2.0.0")?, "2.0.0");
        assert_eq!(supported_version("v2.4.1")?, "2.4.1");
        assert_eq!(supported_version("2.4.2")?, "2.4.2");
        assert_eq!(supported_version("opencode v2.6.6\r\n")?, "2.6.6");
        for input in ["1.9.0", "3.0.0", "2.x", ""] {
            assert!(supported_version(input).is_err(), "{input}");
        }
        Ok(())
    }
}
