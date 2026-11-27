use std::{collections::BTreeMap, io};

use serde::{Deserialize, Serialize};
use t3coder_core::{
    config::ConfigFile,
    orchestration::{PermissionMode, ProviderModel, timestamp},
};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProviderDriver {
    Codex,
    #[serde(alias = "claudeAgent")]
    Claude,
    OpenCode,
    Pi,
    #[serde(alias = "acpRegistry")]
    Acp,
}

impl ProviderDriver {
    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::OpenCode => "OpenCode",
            Self::Pi => "Pi",
            Self::Acp => "ACP",
        }
    }

    pub fn driver_kind(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claudeAgent",
            Self::OpenCode => "opencode",
            Self::Pi => "pi",
            Self::Acp => "acpRegistry",
        }
    }

    pub fn permissions(self) -> &'static [PermissionMode] {
        use PermissionMode::*;
        match self {
            Self::Codex | Self::Claude => &[Supervised, AutoAcceptEdits, Auto, FullAccess],
            Self::OpenCode => &[Supervised, AutoAcceptEdits, FullAccess],
            Self::Pi => &[FullAccess],
            Self::Acp => &[Supervised],
        }
    }

    pub fn default_permission(self) -> PermissionMode {
        match self {
            Self::Pi | Self::Acp => PermissionMode::Supervised,
            _ => PermissionMode::AutoAcceptEdits,
        }
    }

    fn command_key(self) -> &'static str {
        match self {
            Self::Claude => "claude_path",
            Self::OpenCode | Self::Acp => "command",
            Self::Codex | Self::Pi => "binary_path",
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct ProviderInstanceConfig {
    pub driver: ProviderDriver,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(flatten)]
    pub(crate) options: BTreeMap<String, serde_json::Value>,
}

fn enabled() -> bool {
    true
}

impl ProviderInstanceConfig {
    pub(crate) fn builtin(driver: ProviderDriver) -> Self {
        Self {
            driver,
            display_name: None,
            enabled: true,
            options: BTreeMap::new(),
        }
    }

    pub(crate) fn command(&self) -> Option<&str> {
        self.options.get(self.driver.command_key())?.as_str()
    }

    pub(crate) fn set_command(&mut self, command: String) {
        let key = self.driver.command_key();
        if command.is_empty() {
            self.options.remove(key);
        } else {
            self.options
                .insert(key.to_owned(), serde_json::Value::String(command));
        }
    }
}

pub(crate) fn instances(
    config: &ConfigFile,
) -> io::Result<BTreeMap<String, ProviderInstanceConfig>> {
    let mut instances: BTreeMap<String, ProviderInstanceConfig> =
        config.read_section("providers")?.unwrap_or_default();
    for (id, driver) in [
        ("codex", ProviderDriver::Codex),
        ("claude", ProviderDriver::Claude),
        ("opencode", ProviderDriver::OpenCode),
        ("pi", ProviderDriver::Pi),
    ] {
        instances
            .entry(id.to_owned())
            .or_insert_with(|| ProviderInstanceConfig::builtin(driver));
    }
    Ok(instances)
}

#[derive(Clone, Debug)]
pub struct ProviderCatalog {
    pub instance_id: String,
    pub display_name: String,
    pub driver: ProviderDriver,
    pub enabled: bool,
    pub command: Option<String>,
    pub models: Vec<ProviderModel>,
    pub installed: bool,
    pub available: bool,
    pub checked_at: String,
    pub error: Option<String>,
}

impl ProviderCatalog {
    pub(crate) fn new(id: &str, config: &ProviderInstanceConfig) -> Self {
        Self {
            instance_id: id.to_owned(),
            display_name: config
                .display_name
                .clone()
                .unwrap_or_else(|| config.driver.label().to_owned()),
            driver: config.driver,
            enabled: config.enabled,
            command: config.command().map(str::to_owned),
            models: Vec::new(),
            installed: false,
            available: false,
            checked_at: timestamp(),
            error: None,
        }
    }

    pub(crate) fn failed(mut self, error: io::Error) -> Self {
        self.installed = error.kind() != io::ErrorKind::NotFound;
        self.error = Some(error.to_string());
        self
    }
}

pub type ProviderCatalogs = BTreeMap<String, ProviderCatalog>;

pub(crate) fn update_instance(
    file: &ConfigFile,
    id: &str,
    driver: ProviderDriver,
    display_name: String,
    command: String,
    enabled: bool,
    create: bool,
) -> io::Result<()> {
    let valid_id = (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte));
    if !valid_id {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use letters, digits, hyphens or underscores for the provider ID",
        ));
    }
    if enabled && driver == ProviderDriver::Acp && command.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter the ACP agent command",
        ));
    }
    let initial = instances(file)?;
    file.update_section("providers", initial, |configured| {
        let existing = configured.get(id);
        if create && (existing.is_some() || matches!(id, "codex" | "claude" | "opencode" | "pi")) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "The provider ID is in use",
            ));
        }
        if existing.is_some_and(|existing| existing.driver != driver) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The provider driver has changed",
            ));
        }
        let instance = configured
            .entry(id.to_owned())
            .or_insert_with(|| ProviderInstanceConfig::builtin(driver));
        instance.enabled = enabled;
        instance.display_name =
            (!display_name.trim().is_empty()).then(|| display_name.trim().to_owned());
        instance.set_command(command.trim().to_owned());
        Ok(())
    })?;
    Ok(())
}
