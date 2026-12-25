//! Pi imports keep the original file. An imported ID identifies a file
//! relative to this provider instance's external store, never an arbitrary path.
use std::{
    env, fs, io,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Config, rpc::invalid};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalSession {
    pub id: Uuid,
    pub external: PathBuf,
}

impl ExternalSession {
    pub fn resolve(&self, directory: &Path) -> io::Result<PathBuf> {
        let invalid_path = || invalid("Invalid external Pi session path");
        if !(1..=2).contains(&self.external.components().count())
            || !self
                .external
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
            || self.external.extension().is_none_or(|ext| ext != "jsonl")
            || self.external.to_string_lossy().contains(':')
        {
            return Err(invalid_path());
        }
        let path = fs::canonicalize(directory)?.join(&self.external);
        if !path.symlink_metadata()?.is_file() || fs::canonicalize(&path)? != path {
            return Err(invalid_path());
        }
        Ok(path)
    }
}

impl Config {
    pub fn external_session_directory(&self) -> io::Result<PathBuf> {
        let variable = |name: &str| -> io::Result<Option<PathBuf>> {
            let matches = |key: &str| {
                if cfg!(windows) {
                    key.eq_ignore_ascii_case(name)
                } else {
                    key == name
                }
            };
            let value = if let Some(var) = self
                .settings
                .environment
                .iter()
                .find(|var| matches(&var.name))
            {
                if let Some(secret) = &var.secret {
                    env::var_os(&secret.reference)
                        .ok_or_else(|| invalid("Missing Pi session environment reference"))?
                } else {
                    var.value.clone().into()
                }
            } else if let Some((_, value)) = self.env.iter().find(|(key, _)| matches(key)) {
                value.into()
            } else {
                env::var_os(name).unwrap_or_default()
            };
            Ok((!value.is_empty()).then(|| PathBuf::from(value)))
        };
        if let Some(path) = variable("PI_CODING_AGENT_SESSION_DIR")? {
            return ice::runtime::resolve_path(&path);
        }
        let dir = if let Some(dir) = &self.agent_dir {
            std::path::absolute(dir)?
        } else if let Some(dir) = variable("PI_CODING_AGENT_DIR")? {
            ice::runtime::resolve_path(&dir)?
        } else {
            variable(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?
                .or_else(env::home_dir)
                .ok_or_else(|| invalid("Cannot locate the Pi home directory"))?
                .join(".pi/agent")
        };
        Ok(dir.join("sessions"))
    }
}
