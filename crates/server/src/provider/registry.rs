use std::{collections::BTreeMap, io};

mod instance_settings;
use ice::provider::instance::Settings as InstanceSettings;
use ice::{config::ConfigFile, orchestration::timestamp};
use serde::{Deserialize, Serialize};

pub use ice::provider::{ProviderCatalog, ProviderCatalogs, ProviderDriver, ProviderRuntime};

impl ProviderInstanceConfig {
    pub(crate) fn same_launch(&self, other: &Self) -> bool {
        self.driver == other.driver
            && self.options == other.options
            && self.secret_snapshot == other.secret_snapshot
            && self.instance_settings == other.instance_settings
    }

    fn command_key(&self) -> &'static str {
        match self.driver {
            ProviderDriver::Claude => "claude_path",
            ProviderDriver::OpenCode | ProviderDriver::Acp => "command",
            ProviderDriver::Codex | ProviderDriver::Pi | ProviderDriver::Antigravity => {
                "binary_path"
            }
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct ProviderInstanceConfig {
    pub driver: ProviderDriver,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) enabled: Option<bool>,
    #[serde(default, alias = "customModels", skip_serializing_if = "Vec::is_empty")]
    pub custom_models: Vec<ice::provider::CustomModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) instance_settings: Option<InstanceSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claude_settings: Option<InstanceSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secret_snapshot: Option<uuid::Uuid>,
    #[serde(skip)]
    config_directory: std::path::PathBuf,
    #[serde(skip)]
    private_file: Option<std::sync::Arc<std::sync::Mutex<std::fs::File>>>,
    #[serde(flatten)]
    pub(crate) options: BTreeMap<String, serde_json::Value>,
}

impl ProviderInstanceConfig {
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
            .unwrap_or_else(|| self.driver.default_enabled())
    }

    pub(crate) fn builtin(driver: ProviderDriver) -> Self {
        Self {
            driver,
            display_name: None,
            enabled: None,
            custom_models: Vec::new(),
            instance_settings: None,
            claude_settings: None,
            secret_snapshot: None,
            config_directory: Default::default(),
            private_file: None,
            options: BTreeMap::new(),
        }
    }

    pub(crate) fn command(&self) -> Option<&str> {
        self.options.get(self.command_key())?.as_str()
    }

    pub(crate) fn set_command(&mut self, command: String) {
        let key = self.command_key();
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
    Ok(with_builtins(configured_instances(config)?))
}

const BUILTINS: [(&str, ProviderDriver); 5] = [
    ("codex", ProviderDriver::Codex),
    ("claude", ProviderDriver::Claude),
    ("opencode", ProviderDriver::OpenCode),
    ("pi", ProviderDriver::Pi),
    ("antigravity", ProviderDriver::Antigravity),
];

pub(crate) fn configured_instances(
    config: &ConfigFile,
) -> io::Result<BTreeMap<String, ProviderInstanceConfig>> {
    // Pin the immutable private file before a concurrent settings save retires it.
    // Only consumers launching Claude or discovering its history read the contents.
    let read = || {
        config
            .read_section::<BTreeMap<String, ProviderInstanceConfig>>("providers")
            .map(Option::unwrap_or_default)
    };
    let instances = read()?;
    if instances.values().all(|i| i.secret_snapshot.is_none()) {
        return Ok(instances);
    }
    config.with_read_lock(|| {
        let mut instances = read()?;
        for instance in instances.values_mut() {
            instance.config_directory = config
                .path()
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .to_owned();
            if let Some(id) = instance.secret_snapshot {
                instance.private_file =
                    crate::orchestration::SecretStore::open(&instance.config_directory)
                        .and_then(|s| s.provider_file(id))
                        .ok()
                        .map(|file| std::sync::Arc::new(std::sync::Mutex::new(file)));
            }
        }
        Ok(instances)
    })
}

pub(crate) fn with_builtins(
    mut instances: BTreeMap<String, ProviderInstanceConfig>,
) -> BTreeMap<String, ProviderInstanceConfig> {
    for (id, driver) in BUILTINS {
        instances
            .entry(id.to_owned())
            .or_insert_with(|| ProviderInstanceConfig::builtin(driver));
    }
    instances
}

pub(crate) fn catalog(id: &str, config: &ProviderInstanceConfig) -> ProviderCatalog {
    ProviderCatalog {
        instance_id: id.to_owned(),
        display_name: config
            .display_name
            .clone()
            .unwrap_or_else(|| config.driver.label().to_owned()),
        driver: config.driver,
        enabled: config.enabled(),
        project_enabled: BTreeMap::new(),
        custom_models: config.custom_models.clone(),
        instance_settings: config
            .driver
            .has_launch_settings()
            .then(|| config.instance_settings()),
        command: config.command().map(str::to_owned),
        runtime: ProviderRuntime::default(),
        models: Vec::new(),
        installed: false,
        available: false,
        checked_at: timestamp(),
        error: None,
    }
}

pub(crate) fn retain_models(catalog: &mut ProviderCatalog, previous: &ProviderCatalog) {
    let retain = match catalog.driver {
        ProviderDriver::Claude => !catalog.available,
        ProviderDriver::OpenCode => catalog.installed && !catalog.available,
        ProviderDriver::Codex => {
            catalog.installed
                && !catalog.available
                && catalog.runtime.auth != ice::provider::AuthStatus::Unauthenticated
        }
        ProviderDriver::Pi => {
            !catalog.available
                && catalog.error.as_deref() != Some("The provider reported no available models")
        }
        ProviderDriver::Acp | ProviderDriver::Antigravity => false,
    };
    if retain {
        for model in &previous.models {
            if !previous
                .custom_models
                .iter()
                .any(|custom| custom.slug() == model.slug)
                && !catalog
                    .models
                    .iter()
                    .any(|current| current.slug == model.slug)
            {
                catalog.models.push(model.clone());
            }
        }
    }
}

pub(crate) fn include_custom_models(catalog: &mut ProviderCatalog) {
    if catalog.driver == ProviderDriver::Antigravity {
        return;
    }
    // The picker uses the first custom entry for a slug. Apply its explicit
    // options here so the local picker and turn validation see the same model.
    let mut seen = std::collections::BTreeSet::new();
    for custom in &catalog.custom_models {
        if !seen.insert(custom.slug()) {
            continue;
        }
        if let Some(model) = catalog
            .models
            .iter_mut()
            .find(|model| model.slug == custom.slug())
        {
            if let Some(capabilities) = custom.capabilities() {
                ice::provider::apply_option_descriptors(capabilities, model);
            }
        } else {
            catalog.models.push(custom.to_provider_model());
        }
    }
}

pub(crate) fn set_instance_enabled(file: &ConfigFile, id: &str, enabled: bool) -> io::Result<()> {
    file.update_section::<BTreeMap<String, ProviderInstanceConfig>, _>(
        "providers",
        BTreeMap::new(),
        |configured| {
            let instance = instance_mut(configured, id)?;
            validate_command(
                instance.driver,
                instance.command().unwrap_or_default(),
                enabled,
            )?;
            instance.enabled = Some(enabled);
            Ok(())
        },
    )?;
    Ok(())
}

fn instance_mut<'a>(
    configured: &'a mut BTreeMap<String, ProviderInstanceConfig>,
    id: &str,
) -> io::Result<&'a mut ProviderInstanceConfig> {
    Ok(match configured.entry(id.to_owned()) {
        std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::btree_map::Entry::Vacant(entry) => {
            let driver = builtin_driver(id).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Provider instance was removed")
            })?;
            entry.insert(ProviderInstanceConfig::builtin(driver))
        }
    })
}

pub(crate) fn edit_custom_models(
    file: &ConfigFile,
    id: &str,
    edit: impl FnOnce(&mut Vec<ice::provider::CustomModel>) -> io::Result<()>,
) -> io::Result<()> {
    file.update_section("providers", BTreeMap::new(), |instances| {
        edit(&mut instance_mut(instances, id)?.custom_models)
    })?;
    Ok(())
}

pub use ice::provider::InstanceEdit;

pub(crate) fn update_instance(file: &ConfigFile, id: &str, edit: InstanceEdit) -> io::Result<()> {
    let InstanceEdit {
        driver,
        display_name,
        command,
        enabled,
        create,
        custom_models,
        instance_settings,
    } = edit;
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
    validate_command(driver, &command, enabled)?;
    let builtin = builtin_driver(id);
    let mut snapshots = instance_settings::SnapshotEdit::default();
    let result = file.update_section::<BTreeMap<String, ProviderInstanceConfig>, _>(
        "providers",
        BTreeMap::new(),
        |configured| {
            let existing = configured
                .get(id)
                .map(|instance| instance.driver)
                .or(builtin);
            if create && existing.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "The provider ID is in use",
                ));
            }
            if existing.is_some_and(|existing| existing != driver) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "The provider driver has changed",
                ));
            }
            let instance = configured
                .entry(id.to_owned())
                .or_insert_with(|| ProviderInstanceConfig::builtin(driver));
            if let Some(mut settings) = instance_settings {
                if driver == ProviderDriver::Antigravity {
                    let mut protected = std::collections::BTreeSet::new();
                    for var in &mut settings.environment {
                        if var.name.eq_ignore_ascii_case("GEMINI_API_KEY")
                            || var.name.eq_ignore_ascii_case("GOOGLE_GEMINI_BASE_URL")
                        {
                            if !protected.insert(var.name.to_ascii_uppercase()) {
                                return Err(io::Error::new(
                                    io::ErrorKind::InvalidInput,
                                    "Duplicate Antigravity environment option",
                                ));
                            }
                            if var.name.eq_ignore_ascii_case("GEMINI_API_KEY") {
                                var.sensitive = true;
                            } else if var.secret.is_some() {
                                return Err(io::Error::other(
                                    "Enter the gateway address explicitly in Provider → Env",
                                ));
                            }
                        }
                    }
                }
                snapshots.apply(file, instance, settings)?;
            }
            instance.enabled = Some(enabled);
            instance.display_name =
                (!display_name.trim().is_empty()).then(|| display_name.trim().to_owned());
            instance.set_command(command.trim().to_owned());
            if let Some(models) = custom_models {
                instance.custom_models = models;
            }
            Ok(())
        },
    );
    snapshots.finish(result.is_ok());
    result.map(|_| ())
}

pub(crate) fn remove_instance(file: &ConfigFile, id: &str) -> io::Result<()> {
    if builtin_driver(id).is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Built-in providers cannot be removed",
        ));
    }
    let (_, old) = file.update_section::<BTreeMap<String, ProviderInstanceConfig>, _>(
        "providers",
        BTreeMap::new(),
        |configured| {
            let removed = configured.remove(id).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Cannot remove this provider. The instance is missing from this environment. Refresh the provider list.",
                )
            })?;
            Ok(removed.secret_snapshot)
        },
    )?;
    if let Some(old) = old
        && let Some(dir) = file.path().parent()
    {
        crate::orchestration::SecretStore::open(dir)?.remove_provider_values(old);
    }
    Ok(())
}

pub(crate) fn remove_antigravity(file: &ConfigFile, id: &str) -> io::Result<()> {
    let (_, old) = file.update_section::<BTreeMap<String, ProviderInstanceConfig>, _>(
        "providers",
        BTreeMap::new(),
        |configured| {
            if id == "antigravity" && !configured.contains_key(id) {
                return Ok(None);
            }
            if configured
                .get(id)
                .is_none_or(|c| c.driver != ProviderDriver::Antigravity)
            {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "Antigravity instance is not configured",
                ));
            }
            Ok(configured.remove(id).and_then(|c| c.secret_snapshot))
        },
    )?;
    if let Some(old) = old
        && let Some(dir) = file.path().parent()
    {
        crate::orchestration::SecretStore::open(dir)?.remove_provider_values(old);
    }
    Ok(())
}

fn builtin_driver(id: &str) -> Option<ProviderDriver> {
    BUILTINS
        .iter()
        .find_map(|(builtin, driver)| (*builtin == id).then_some(*driver))
}

fn validate_command(driver: ProviderDriver, command: &str, enabled: bool) -> io::Result<()> {
    if enabled && driver == ProviderDriver::Acp && command.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Enter the ACP agent command",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_a_provider_keeps_its_runtime_options() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let file = ConfigFile::new(directory.path().join("config.toml"));
        std::fs::write(
            file.path(),
            "[providers.pi]\ndriver = \"pi\"\ndisplay_name = \"Local Pi\"\nbinary_path = \"pi-local\"\nargs = [\"--offline\"]\n",
        )?;

        assert!(!instances(&file)?["pi"].enabled());
        set_instance_enabled(&file, "pi", false)?;
        let after = configured_instances(&file)?;
        let pi = after
            .get("pi")
            .ok_or_else(|| io::Error::other("Missing Pi settings"))?;
        assert!(!pi.enabled());
        assert_eq!(pi.display_name.as_deref(), Some("Local Pi"));
        assert_eq!(pi.command(), Some("pi-local"));
        assert_eq!(
            pi.options.get("args"),
            Some(&serde_json::json!(["--offline"]))
        );

        set_instance_enabled(&file, "codex", false)?;
        let after = configured_instances(&file)?;
        let codex = after
            .get("codex")
            .ok_or_else(|| io::Error::other("Missing Codex settings"))?;
        assert_eq!(codex.driver, ProviderDriver::Codex);
        assert!(!codex.enabled());
        assert!(!after["pi"].enabled());
        Ok(())
    }
}
