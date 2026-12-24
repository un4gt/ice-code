use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use ice::environment::{EnvironmentIdentity, EnvironmentSource};
use uuid::Uuid;

pub(crate) struct LocalEnvironment(EnvironmentIdentity);

impl LocalEnvironment {
    pub(crate) fn load(state_dir: &Path) -> io::Result<Self> {
        let id = load_environment_id(state_dir)?;
        // A WSL distribution often has exactly the same hostname as its Windows host.
        let distro = std::env::var("WSL_DISTRO_NAME").ok();
        let name = if cfg!(target_os = "linux")
            && let Some(distro) = distro.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            format!("WSL · {distro}")
        } else {
            hostname::get()
                .ok()
                .and_then(|name| name.into_string().ok())
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "ice code".into())
        };
        Ok(Self(EnvironmentIdentity { id, name }))
    }
}

impl EnvironmentSource for LocalEnvironment {
    fn identity(&self) -> &EnvironmentIdentity {
        &self.0
    }
}

fn load_environment_id(state_dir: &Path) -> io::Result<Uuid> {
    let path = state_dir.join("environment-id");
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let identity = Uuid::new_v4();
            let mut file = tempfile::NamedTempFile::new_in(state_dir)?;
            writeln!(file, "{identity}")?;
            file.as_file().sync_all()?;
            match file.persist_noclobber(&path) {
                Ok(_) => return Ok(identity),
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    fs::read_to_string(&path)?
                }
                Err(error) => return Err(error.error),
            }
        }
        Err(error) => return Err(error),
    };
    Uuid::parse_str(contents.trim())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
