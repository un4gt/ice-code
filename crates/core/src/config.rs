//! User settings shared by the desktop and the local service.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Serialize, de::DeserializeOwned};
use toml::{Table, Value};

use crate::runtime::resolve_path;

#[derive(Clone, Debug)]
pub struct ConfigFile {
    path: PathBuf,
}

impl ConfigFile {
    pub fn user() -> io::Result<Self> {
        resolve_path(Path::new("~/.config/ice/config.toml")).map(Self::new)
    }

    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn read_section<T: DeserializeOwned>(&self, name: &str) -> io::Result<Option<T>> {
        self.read()?.remove(name).map(decode).transpose()
    }

    /// Hold a consistent view while opening files referenced by the configuration.
    pub fn with_read_lock<T>(&self, read: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let lock = fs::File::open(self.path.with_extension("toml.lock")).or_else(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                self.lock_file()
            } else {
                Err(error)
            }
        })?;
        lock.lock_shared()?;
        read()
    }

    /// Apply an edit to the latest version on disk. An absent section is seeded
    /// from the caller's defaults or its legacy settings.
    pub fn update_section<T: DeserializeOwned + Serialize, R>(
        &self,
        name: &str,
        initial: T,
        edit: impl FnOnce(&mut T) -> io::Result<R>,
    ) -> io::Result<(T, R)> {
        let lock = self.lock_file()?;
        lock.lock()?;
        let directory = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("Missing configuration directory"))?;

        let mut document = self.read()?;
        let mut section = document
            .get(name)
            .cloned()
            .map(decode)
            .transpose()?
            .unwrap_or(initial);
        let before = Table::try_from(&section).map_err(io::Error::other)?;
        let result = edit(&mut section)?;
        let after = Table::try_from(&section).map_err(io::Error::other)?;

        match document.get_mut(name) {
            Some(Value::Table(current)) => {
                if before == after {
                    return Ok((section, result));
                }
                apply_changes(current, &before, after);
            }
            Some(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Expected a table for [{name}]"),
                ));
            }
            None => {
                document.insert(name.to_owned(), Value::Table(after));
            }
        }

        let contents = toml::to_string_pretty(&document).map_err(io::Error::other)?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(contents.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(&self.path).map_err(|error| error.error)?;
        Ok((section, result))
    }

    fn lock_file(&self) -> io::Result<fs::File> {
        let directory = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Expected a configuration directory",
                )
            })?;
        fs::create_dir_all(directory)?;
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.with_extension("toml.lock"))
    }

    fn read(&self) -> io::Result<Table> {
        match fs::read_to_string(&self.path) {
            Ok(contents) => toml::from_str(&contents)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Table::new()),
            Err(error) => Err(error),
        }
    }
}

fn decode<T: DeserializeOwned>(value: Value) -> io::Result<T> {
    value
        .try_into()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn apply_changes(current: &mut Table, before: &Table, after: Table) {
    for key in before.keys().filter(|key| !after.contains_key(*key)) {
        current.remove(key);
    }
    for (key, value) in after {
        let previous = before.get(&key);
        if previous == Some(&value) {
            continue;
        }
        match (current.get_mut(&key), previous, value) {
            (Some(Value::Table(stored)), Some(Value::Table(before)), Value::Table(after)) => {
                apply_changes(stored, before, after);
            }
            (_, _, value) => {
                current.insert(key, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Default, Deserialize, Serialize)]
    #[serde(default)]
    struct Settings {
        enabled: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    }

    #[test]
    fn updating_a_section_keeps_unrecognized_keys_and_other_sections() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let file = ConfigFile::new(directory.path().join("config.toml"));
        fs::write(
            file.path(),
            "[desktop]\nenabled = false\nmodel = 'old'\nunknown = 42\n[providers.pi]\nenabled = true\n",
        )?;
        file.update_section("desktop", Settings::default(), |settings| {
            settings.enabled = true;
            settings.model = None;
            Ok(())
        })?;
        let document = file.read()?;
        let desktop = document
            .get("desktop")
            .and_then(Value::as_table)
            .expect("desktop table");
        assert_eq!(desktop.get("unknown").and_then(Value::as_integer), Some(42));
        assert_eq!(desktop.get("enabled").and_then(Value::as_bool), Some(true));
        assert!(!desktop.contains_key("model"));
        assert!(document.contains_key("providers"));
        Ok(())
    }

    #[test]
    fn invalid_config_survives_a_failed_update() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let file = ConfigFile::new(directory.path().join("config.toml"));
        let malformed = "[desktop\nenabled = true\n";
        fs::write(file.path(), malformed)?;
        assert_eq!(
            file.update_section("desktop", Settings::default(), |_| Ok(()))
                .err()
                .map(|error| error.kind()),
            Some(io::ErrorKind::InvalidData),
        );
        assert_eq!(fs::read_to_string(file.path())?, malformed);
        Ok(())
    }
}
