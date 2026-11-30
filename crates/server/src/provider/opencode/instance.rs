use std::{
    collections::HashSet,
    fs::{File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use t3coder_core::orchestration::ProviderModel;
use tokio::time::{sleep, timeout};

use super::{
    OpenCode,
    api::{Api, protocol},
    process::{self, Process, STARTUP_TIMEOUT},
};

pub(crate) const VERSION: &str = "2.4.2";
const CATALOG_ATTEMPTS: usize = 8;

/// The owner is shared by all checkouts of one provider instance.
/// A separate instance ID gets a separate database and process.
pub(crate) struct Instance {
    pub(super) api: Api,
    process: Process,
    sessions: Arc<Mutex<HashSet<String>>>,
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
    pid: u32,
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

#[derive(Deserialize, PartialEq, Eq, Serialize)]
pub(super) struct ModelRef {
    #[serde(rename = "providerID")]
    provider_id: String,
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) variant: Option<String>,
}

#[derive(Deserialize)]
struct ModelInfo {
    #[serde(flatten)]
    reference: ModelRef,
    name: String,
    enabled: bool,
    variants: Vec<Variant>,
}

#[derive(Deserialize)]
struct Variant {
    id: String,
}

impl Instance {
    #[cfg(test)]
    pub(super) fn from_fixture(api: Api, process: Process) -> Arc<Self> {
        Arc::new(Self {
            api,
            process,
            sessions: Arc::default(),
        })
    }

    pub(crate) async fn start(
        executable: &crate::provider::discovery::Executable,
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
        let api = match handshake(&process, ready, password).await {
            Ok(api) => api,
            Err(error) => {
                let cleanup = process.shutdown().await;
                return Err(cleanup.err().unwrap_or(error));
            }
        };
        Ok(Arc::new(Self {
            api,
            process,
            sessions: Arc::default(),
        }))
    }

    /// Create a connection scoped to a checked-out directory. Shutdown on that
    /// connection releases its session without stopping this owner.
    pub(crate) async fn attach(self: &Arc<Self>, cwd: &Path) -> io::Result<OpenCode> {
        let directory = self.resolve_location(cwd).await?;
        Ok(OpenCode::attached(self.clone(), directory))
    }

    pub(crate) async fn inventory(
        &self,
        cwd: &Path,
    ) -> io::Result<t3coder_core::provider::inventory::Inventory> {
        use t3coder_core::provider::inventory::{Inventory, Skill};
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

    pub(crate) async fn catalog(&self, cwd: &Path) -> io::Result<Vec<ProviderModel>> {
        let directory = self.resolve_location(cwd).await?;
        let directory_arg = wire_path(&directory)?;
        let mut models = Vec::new();
        for attempt in 0..CATALOG_ATTEMPTS {
            let request = self
                .api
                .get(&["model"])
                .query(&[("location[directory]", &directory_arg)]);
            let catalog: Located<Vec<ModelInfo>> = Api::json(request).await?;
            verify_location(&directory, &catalog.location).await?;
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
        if models.is_empty() {
            return Ok(Vec::new());
        }
        let default = self.default_model(&directory).await?;
        Ok(models
            .into_iter()
            .map(|model| ProviderModel {
                slug: model.reference.slug(),
                name: model.name,
                is_default: default.as_ref() == Some(&model.reference),
                reasoning_efforts: model
                    .variants
                    .into_iter()
                    .map(|variant| variant.id)
                    .collect(),
                default_reasoning_effort: None,
                supports_fast: false,
            })
            .collect())
    }

    pub(crate) async fn shutdown(&self) -> io::Result<()> {
        self.process.shutdown().await
    }

    pub(crate) fn is_running(&self) -> bool {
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

impl ModelRef {
    pub(super) fn parse(slug: &str, effort: Option<&str>) -> io::Result<Self> {
        let (provider_id, model) = slug.split_once('/').ok_or_else(invalid_model)?;
        let (id, variant) = model
            .split_once('#')
            .map_or((model, None), |(id, variant)| (id, Some(variant)));
        let variant = effort.or(variant);
        if provider_id.trim().is_empty()
            || provider_id.contains('#')
            || id.trim().is_empty()
            || variant.is_some_and(|variant| variant.trim().is_empty() || variant.contains('#'))
        {
            return Err(invalid_model());
        }
        Ok(Self {
            provider_id: provider_id.into(),
            id: id.into(),
            variant: variant.map(str::to_owned),
        })
    }

    fn slug(&self) -> String {
        format!("{}/{}", self.provider_id, self.id)
    }
}

fn invalid_model() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Use an OpenCode model reference of the form provider/model",
    )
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

async fn verify_cli(
    executable: &crate::provider::discovery::Executable,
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
        let version = line.trim();
        if version.strip_prefix("opencode v").unwrap_or(version) != VERSION {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Ice Code requires OpenCode CLI 2.4.2",
            ));
        }
        Ok(())
    })
    .await;
    match result {
        Ok(Ok(())) => Ok(()),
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
    process: &Process,
    ready: tokio::sync::oneshot::Receiver<io::Result<String>>,
    password: String,
) -> io::Result<Api> {
    let line = process::startup_line(ready).await?;
    let ready: Ready =
        serde_json::from_str(&line).map_err(|_| protocol("Invalid OpenCode readiness JSON"))?;
    let api = Api::new(&ready.url, password)?;
    let info: ServerInfo = Api::json(api.get(&["info"])).await?;
    if info.version != VERSION {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "OpenCode server version differs from 2.4.2",
        ));
    }
    if info.pid != process.pid {
        return Err(protocol(
            "OpenCode server PID does not match the launched process",
        ));
    }
    Ok(api)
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
