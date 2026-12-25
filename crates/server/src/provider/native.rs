use std::{collections::BTreeMap, io, path::Path, sync::Arc, time::Duration};

use ice::orchestration::ProviderModel;
use serde::de::DeserializeOwned;
use tokio::{sync::Mutex, time::timeout};

use super::{
    Provider,
    acp::Acp,
    claude::Claude,
    opencode::{self, OpenCode},
    pi::{self, Pi},
    registry::{ProviderDriver, ProviderInstanceConfig, ProviderRuntime},
};

#[derive(Default)]
pub(crate) struct NativeProviders {
    opencode: Mutex<BTreeMap<String, OpenCodeInstance>>,
}

struct OpenCodeInstance {
    executable: super::discovery::Executable,
    instance: Arc<opencode::Instance>,
}

pub(crate) enum Connected {
    Claude(Claude),
    OpenCode(OpenCode),
    Pi(Pi),
    Acp(Box<Acp>),
}

impl Connected {
    pub(crate) fn provider(&mut self) -> &mut dyn Provider {
        match self {
            Self::Claude(provider) => provider,
            Self::OpenCode(provider) => provider,
            Self::Pi(provider) => provider,
            Self::Acp(provider) => provider.as_mut(),
        }
    }

    pub(crate) async fn close(&mut self) -> io::Result<()> {
        timeout(Duration::from_secs(10), async {
            match self {
                Self::Claude(provider) => provider.shutdown().await,
                Self::OpenCode(provider) => provider.shutdown().await,
                Self::Pi(provider) => provider.shutdown().await,
                Self::Acp(provider) => provider.shutdown().await,
            }
        })
        .await
        .map_err(io::Error::other)?
    }
}

impl NativeProviders {
    pub(crate) async fn connect(
        &self,
        config: &ProviderInstanceConfig,
        cwd: &Path,
        userdata: &Path,
        instance_id: &str,
        servers: &BTreeMap<String, serde_json::Value>,
    ) -> io::Result<Connected> {
        match config.driver {
            ProviderDriver::Claude => Claude::connect(
                &claude_config(config, userdata)?,
                cwd,
                userdata,
                instance_id,
            )
            .await
            .map(|mut provider| {
                provider.mcp_servers = crate::mcp::configuration::sdk_servers(servers);
                if servers.contains_key("ice-code") {
                    provider.orchestration_instructions = Some(crate::mcp::instructions().into());
                }
                Connected::Claude(provider)
            }),
            ProviderDriver::OpenCode => self
                .opencode(
                    config,
                    cwd,
                    userdata,
                    instance_id,
                    &mut ProviderRuntime::default(),
                )
                .await?
                .attach(cwd)
                .await
                .map(Connected::OpenCode),
            ProviderDriver::Pi => {
                let mut config = pi_config(config)?;
                config.mcp_servers = servers.clone();
                if servers.contains_key("ice-code") {
                    config.orchestration_instructions = Some(crate::mcp::instructions().into());
                }
                Pi::connect(&config, cwd, userdata, instance_id)
                    .await
                    .map(Connected::Pi)
            }
            ProviderDriver::Antigravity => {
                let launch = super::antigravity::Launch::prepare(
                    &antigravity_config(config)?,
                    userdata,
                    instance_id,
                    &mut Default::default(),
                )
                .await?;
                Acp::connect(&launch.config(), cwd, userdata, instance_id)
                    .await
                    .map(|mut provider| {
                        provider.set_servers(servers);
                        Connected::Acp(Box::new(provider))
                    })
            }
            ProviderDriver::Acp => Acp::connect(&decode(config)?, cwd, userdata, instance_id)
                .await
                .map(|mut provider| {
                    provider.set_servers(servers);
                    Connected::Acp(Box::new(provider))
                }),
            ProviderDriver::Codex => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Use the Codex session adapter for Codex",
            )),
        }
    }

    pub(crate) async fn inventory(
        &self,
        config: &ProviderInstanceConfig,
        cwd: &Path,
        userdata: &Path,
        id: &str,
    ) -> io::Result<ice::provider::inventory::Inventory> {
        match config.driver {
            ProviderDriver::Claude => {
                Claude::inventory(&claude_config(config, userdata)?, cwd).await
            }
            ProviderDriver::OpenCode => {
                self.opencode(config, cwd, userdata, id, &mut Default::default())
                    .await?
                    .inventory(cwd)
                    .await
            }
            ProviderDriver::Pi => Pi::inventory(&pi_config(config)?, cwd).await,
            ProviderDriver::Antigravity => {
                let launch = super::antigravity::Launch::prepare(
                    &antigravity_config(config)?,
                    userdata,
                    id,
                    &mut Default::default(),
                )
                .await?;
                let mut inventory = Acp::inventory(&launch.config(), cwd, userdata, id).await?;
                let workspace = cwd.to_owned();
                let profile = launch.profile.clone();
                let mut skills = tokio::task::spawn_blocking(move || {
                    super::antigravity::skills::discover(
                        &workspace,
                        &profile,
                        std::env::home_dir().as_deref(),
                    )
                })
                .await
                .map_err(io::Error::other)??;
                skills.append(&mut inventory.skills);
                inventory.skills = skills;
                Ok(inventory)
            }
            ProviderDriver::Acp => Acp::inventory(&decode(config)?, cwd, userdata, id).await,
            ProviderDriver::Codex => Err(io::Error::other("Expected a native provider")),
        }
    }

    pub(crate) async fn probe(
        &self,
        config: &ProviderInstanceConfig,
        cwd: &Path,
        userdata: &Path,
        instance_id: &str,
        runtime: &mut ProviderRuntime,
    ) -> io::Result<Vec<ProviderModel>> {
        match config.driver {
            ProviderDriver::Claude => {
                Claude::probe(&claude_config(config, userdata)?, cwd, runtime).await
            }
            ProviderDriver::OpenCode => {
                self.opencode(config, cwd, userdata, instance_id, runtime)
                    .await?
                    .catalog(cwd)
                    .await
            }
            ProviderDriver::Pi => Pi::probe(&pi_config(config)?, cwd, runtime).await,
            ProviderDriver::Antigravity => {
                super::antigravity::probe(
                    &antigravity_config(config)?,
                    userdata,
                    instance_id,
                    runtime,
                )
                .await
            }
            ProviderDriver::Acp => Acp::probe(&decode(config)?, cwd, userdata, instance_id).await,
            ProviderDriver::Codex => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Use the Codex model catalog for Codex",
            )),
        }
    }

    pub(crate) async fn opencode(
        &self,
        config: &ProviderInstanceConfig,
        cwd: &Path,
        userdata: &Path,
        instance_id: &str,
        runtime: &mut ProviderRuntime,
    ) -> io::Result<Arc<opencode::Instance>> {
        let config: opencode::Config = decode(config)?;
        let executable = config.executable().await?;
        executable.report(runtime);
        let mut instances = self.opencode.lock().await;
        if let Some(current) = instances.get(instance_id)
            && current.instance.is_running()
        {
            if current.executable == executable {
                runtime.version = Some(current.instance.version().to_owned());
                return Ok(current.instance.clone());
            }
            if Arc::strong_count(&current.instance) > 1 {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "The previous OpenCode process is still in use",
                ));
            }
        }
        if let Some(previous) = instances.remove(instance_id) {
            let _ = previous.instance.shutdown().await;
        }
        let instance = opencode::Instance::start(&executable, cwd, userdata, instance_id).await?;
        runtime.version = Some(instance.version().to_owned());
        instances.insert(
            instance_id.to_owned(),
            OpenCodeInstance {
                executable,
                instance: instance.clone(),
            },
        );
        Ok(instance)
    }

    pub(crate) async fn stop_opencode(&self, instance_id: &str) {
        let removed = self.opencode.lock().await.remove(instance_id);
        if let Some(entry) = removed {
            let _ = timeout(Duration::from_secs(6), entry.instance.shutdown()).await;
        }
    }

    pub(crate) async fn shutdown(&self) {
        let instances = std::mem::take(&mut *self.opencode.lock().await);
        futures_util::future::join_all(instances.into_values().map(|entry| async move {
            let _ = timeout(Duration::from_secs(6), entry.instance.shutdown()).await;
        }))
        .await;
    }
}

pub(crate) fn pi_config(config: &ProviderInstanceConfig) -> io::Result<pi::Config> {
    let settings = config.resolved_instance_settings()?;
    let mut runtime = pi::Config {
        settings,
        agent_dir: config
            .options
            .get("agent_dir")
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()?,
        ..Default::default()
    };
    if let Some(path) = config.command() {
        runtime.binary_path = path.into();
    }
    runtime.launch_args = ice::provider::instance::launch_arguments(&runtime.settings.launch_args);
    for var in &runtime.settings.environment {
        if var.secret.is_none() {
            runtime.env.insert(var.name.clone(), var.value.clone());
        }
    }
    Ok(runtime)
}

pub(crate) fn antigravity_config(
    config: &ProviderInstanceConfig,
) -> io::Result<super::antigravity::Config> {
    Ok(super::antigravity::Config {
        binary_path: config.command().map(str::to_owned),
        settings: config.resolved_instance_settings()?,
    })
}

pub(crate) fn claude_config(
    config: &ProviderInstanceConfig,
    userdata: &Path,
) -> io::Result<super::claude::Config> {
    let mut runtime: super::claude::Config = decode(config)?;
    runtime.managed_runtime = Some(userdata.join("providers/claude"));
    runtime.settings = config.resolved_instance_settings()?;
    runtime.pinned_aliases = config
        .custom_models
        .iter()
        .map(|m| m.slug())
        .filter(|s| matches!(*s, "opus" | "sonnet" | "haiku" | "fable"))
        .map(str::to_owned)
        .collect();
    Ok(runtime)
}

fn decode<T: DeserializeOwned>(config: &ProviderInstanceConfig) -> io::Result<T> {
    let fields = config
        .options
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    serde_json::from_value(serde_json::Value::Object(fields))
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}
