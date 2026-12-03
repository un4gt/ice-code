use super::*;
use crate::orchestration::SecretStore;
use t3coder_core::provider::instance::Variable;
use uuid::Uuid;

impl ProviderInstanceConfig {
    pub(crate) fn instance_settings(&self) -> InstanceSettings {
        self.instance_settings
            .clone()
            .or_else(|| self.claude_settings.clone())
            .unwrap_or_else(|| {
                let text = |key: &str| {
                    self.options
                        .get(key)
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_owned()
                };
                let environment = self
                    .options
                    .get("env")
                    .and_then(|v| v.as_object())
                    .into_iter()
                    .flatten()
                    .filter_map(|(name, v)| {
                        v.as_str()?;
                        Some(Variable {
                            name: name.clone(),
                            value_redacted: true,
                            sensitive: true,
                            ..Default::default()
                        })
                    })
                    .collect();
                InstanceSettings {
                    claude: t3coder_core::provider::claude::Settings {
                        home_path: text("home_path"),
                        ..Default::default()
                    },
                    launch_args: self
                        .options
                        .get("launch_args")
                        .and_then(|v| v.as_array())
                        .map(|args| {
                            args.iter()
                                .filter_map(|arg| arg.as_str())
                                .map(|arg| {
                                    format!(
                                        "\"{}\"",
                                        arg.replace('\\', "\\\\").replace('"', "\\\"")
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_else(|| text("launch_args")),
                    environment,
                    ..Default::default()
                }
            })
    }

    fn secret_values(&self, directory: &std::path::Path) -> io::Result<BTreeMap<String, String>> {
        if let Some(id) = self.secret_snapshot {
            if let Some(file) = &self.private_file {
                use std::io::Seek;
                let mut file = file
                    .lock()
                    .map_err(|_| io::Error::other("Private settings lock poisoned"))?;
                file.rewind()?;
                return Ok(serde_json::from_reader(&mut *file)?);
            }
            return Ok(serde_json::from_reader(
                SecretStore::open(directory)?.provider_file(id)?,
            )?);
        }
        if self.instance_settings.is_none()
            && self.claude_settings.is_none()
            && let Some(env) = self.options.get("env")
        {
            return Ok(serde_json::from_value(env.clone())?);
        }
        Ok(BTreeMap::new())
    }

    pub(crate) fn resolved_instance_settings(&self) -> io::Result<InstanceSettings> {
        let mut settings = self.instance_settings();
        if !settings.environment.iter().any(|v| v.value_redacted) {
            return Ok(settings);
        }
        let mut values = self.secret_values(&self.config_directory)?;
        for var in &mut settings.environment {
            if var.value_redacted {
                var.value = values
                    .remove(&var.name)
                    .ok_or_else(|| io::Error::other("Missing saved provider variable"))?;
                var.value_redacted = false;
            }
        }
        Ok(settings)
    }
}

#[derive(Default)]
pub(super) struct SnapshotEdit {
    store: Option<SecretStore>,
    previous: Option<Uuid>,
    next: Option<Uuid>,
}

impl SnapshotEdit {
    pub(super) fn apply(
        &mut self,
        file: &ConfigFile,
        instance: &mut ProviderInstanceConfig,
        mut settings: InstanceSettings,
    ) -> io::Result<()> {
        if !instance.driver.has_launch_settings() {
            return Err(io::Error::other(
                "Provider does not support launch settings",
            ));
        }
        settings.validate()?;
        if settings
            .environment
            .iter()
            .filter_map(|v| v.secret.as_ref())
            .any(|r| r.provider != "env" || r.reference.contains(['=', '\0']))
        {
            return Err(io::Error::other("Unknown environment secret reference"));
        }
        let secrets = settings.environment.iter().any(|v| v.sensitive);
        if secrets || instance.secret_snapshot.is_some() {
            let store = SecretStore::open(
                file.path()
                    .parent()
                    .ok_or_else(|| io::Error::other("Missing config directory"))?,
            )?;
            let previous = instance.secret_values(
                file.path()
                    .parent()
                    .ok_or_else(|| io::Error::other("Missing config directory"))?,
            )?;
            let mut next = BTreeMap::new();
            for var in &mut settings.environment {
                if var.sensitive && var.secret.is_none() {
                    let value = if var.value_redacted {
                        previous
                            .get(&var.name)
                            .cloned()
                            .ok_or_else(|| io::Error::other("Saved variable was removed"))?
                    } else {
                        std::mem::take(&mut var.value)
                    };
                    next.insert(var.name.clone(), value);
                    var.value_redacted = true;
                }
            }
            if next != previous || (instance.secret_snapshot.is_none() && !next.is_empty()) {
                self.next = if next.is_empty() {
                    None
                } else {
                    Some(store.save_provider_values(&next)?)
                };
                self.previous = instance.secret_snapshot;
                instance.secret_snapshot = self.next;
                self.store = Some(store);
            }
        }
        for key in ["home_path", "launch_args", "env"] {
            instance.options.remove(key);
        }
        // Edit the existing table in place so ConfigFile preserves unrecognized keys.
        if instance.claude_settings.is_some() && instance.instance_settings.is_none() {
            instance.claude_settings = Some(settings);
        } else {
            instance.instance_settings = Some(settings);
        }
        Ok(())
    }

    pub(super) fn finish(self, committed: bool) {
        if let (Some(store), Some(id)) = (
            self.store,
            if committed { self.previous } else { self.next },
        ) {
            store.remove_provider_values(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editing_legacy_claude_settings_preserves_unknown_keys_and_other_instances() -> io::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let file = ConfigFile::new(dir.path().join("config.toml"));
        std::fs::write(
            file.path(),
            "[providers.claude]\ndriver='claude'\n[providers.claude.claude_settings]\nlaunchArgs='--chrome'\nfutureOption='keep-this'\n[providers.pi]\ndriver='pi'\nlaunch_args=['--no-mcp']\n",
        )?;
        let entries = instances(&file)?;
        let mut settings = entries["claude"].instance_settings();
        assert_eq!(settings.launch_args, "--chrome");
        settings.claude.usage_access = true;
        update_instance(
            &file,
            "claude",
            InstanceEdit {
                driver: ProviderDriver::Claude,
                display_name: "Claude".into(),
                command: String::new(),
                enabled: true,
                create: false,
                custom_models: None,
                instance_settings: Some(settings),
            },
        )?;
        let entries = instances(&file)?;
        assert!(entries["claude"].instance_settings().claude.usage_access);
        assert!(std::fs::read_to_string(file.path())?.contains("keep-this"));
        assert_eq!(
            t3coder_core::provider::instance::launch_arguments(
                &entries["pi"].instance_settings().launch_args
            ),
            ["--no-mcp"]
        );
        Ok(())
    }
    #[test]
    fn private_values_survive_redacted_edits_and_stay_scoped_to_one_instance() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = ConfigFile::new(dir.path().join("config.toml"));
        let save = |id, settings, create| {
            update_instance(
                &file,
                id,
                InstanceEdit {
                    driver: ProviderDriver::Claude,
                    display_name: id.into(),
                    command: String::new(),
                    enabled: true,
                    create,
                    custom_models: None,
                    instance_settings: Some(settings),
                },
            )
        };
        for (id, value) in [("claude", "synthetic-one"), ("second", "synthetic-two")] {
            save(
                id,
                InstanceSettings {
                    environment: vec![Variable {
                        name: "ICE_TEST_SECRET".into(),
                        value: value.into(),
                        sensitive: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                id == "second",
            )?;
        }
        let current = instances(&file)?;
        let mut visible = current["claude"].instance_settings();
        assert!(visible.environment[0].value_redacted && visible.environment[0].value.is_empty());
        assert!(!std::fs::read_to_string(file.path())?.contains("synthetic-"));
        let mut envelope = serde_json::json!({"driver":"claudeAgent", "config":{}});
        visible.write_instance(&mut envelope);
        assert_eq!(
            InstanceSettings::default().read_instance(&envelope)?,
            visible
        );
        visible.claude.home_path = "~/custom".into();
        save("claude", visible.clone(), false)?;
        let configured = instances(&file)?;
        for (id, expected) in [("claude", "synthetic-one"), ("second", "synthetic-two")] {
            assert_eq!(
                configured[id].resolved_instance_settings()?.environment[0].value,
                expected
            );
        }
        visible.claude.auto_compact_window = "999".into();
        assert!(save("claude", visible.clone(), false).is_err());
        visible.claude.auto_compact_window = "786432".into();
        visible.environment.clear();
        save("claude", visible, false)?;
        // A process that already selected the old configuration can finish launching
        // while a subsequent settings change removes its private value.
        assert_eq!(
            configured["claude"]
                .resolved_instance_settings()?
                .environment[0]
                .value,
            "synthetic-one"
        );
        assert!(
            instances(&file)?["claude"]
                .resolved_instance_settings()?
                .environment
                .is_empty()
        );
        Ok(())
    }
}
