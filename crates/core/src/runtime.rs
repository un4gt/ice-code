//! Runtime paths, modes and binding rules shared by the local launchers.

use std::{
    env, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{self, Path, PathBuf},
};

pub const DEFAULT_PORT: u16 = 3774;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RuntimeMode {
    #[default]
    Web,
    Desktop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimePaths {
    base_dir: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeBinding {
    address: SocketAddr,
    fallback_address: Option<SocketAddr>,
}

impl RuntimeBinding {
    /// Resolve a loopback address and the fallback allowed after a port conflict.
    pub fn resolve(mode: RuntimeMode, host: Option<IpAddr>, port: Option<u16>) -> io::Result<Self> {
        let host = host.unwrap_or(Ipv4Addr::LOCALHOST.into());
        if !host.is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--host must be a loopback address (such as 127.0.0.1 or ::1)",
            ));
        }
        Ok(Self {
            address: SocketAddr::new(host, port.unwrap_or(DEFAULT_PORT)),
            fallback_address: (mode == RuntimeMode::Web && port.is_none())
                .then(|| SocketAddr::new(host, 0)),
        })
    }

    /// Resolve a LAN binding (`0.0.0.0`) and the fallback allowed after a port conflict.
    pub fn resolve_lan(mode: RuntimeMode, port: Option<u16>) -> io::Result<Self> {
        let host: IpAddr = Ipv4Addr::UNSPECIFIED.into();
        Ok(Self {
            address: SocketAddr::new(host, port.unwrap_or(DEFAULT_PORT)),
            fallback_address: (mode == RuntimeMode::Web && port.is_none())
                .then(|| SocketAddr::new(host, 0)),
        })
    }

    pub fn address(self) -> SocketAddr {
        self.address
    }

    pub fn fallback_address(self) -> Option<SocketAddr> {
        self.fallback_address
    }
}

impl RuntimePaths {
    /// Prefer an explicit directory, then ICE_HOME, then the user's ~/.ice.
    pub fn resolve(base_dir: Option<PathBuf>) -> io::Result<Self> {
        let configured = base_dir.or_else(|| {
            env::var_os("ICE_HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        });
        let base_dir = match configured {
            Some(path) => resolve_path(&path)?,
            None => {
                let home = env::home_dir().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "Set ICE_HOME or pass --base-dir")
                })?;
                path::absolute(home.join(".ice"))?
            }
        };
        Ok(Self { base_dir })
    }

    pub fn userdata_dir(&self) -> PathBuf {
        self.base_dir.join("userdata")
    }
}

/// Expand a leading `~` component and resolve relative paths at the caller.
pub fn resolve_path(path: &Path) -> io::Result<PathBuf> {
    if let Ok(relative) = path.strip_prefix("~") {
        let home = env::home_dir().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Cannot expand ~ without a home directory",
            )
        })?;
        return path::absolute(home.join(relative));
    }
    path::absolute(path)
}
