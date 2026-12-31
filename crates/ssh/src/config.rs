use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    str::FromStr,
};

/// Store the user's alias so OpenSSH applies Host, ProxyJump and IdentityFile on each run.
/// Deserialize through the same validation used by the add-environment form.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Target {
    pub(crate) destination: String,
    pub(crate) port: Option<u16>,
}

impl FromStr for Target {
    type Err = io::Error;

    fn from_str(value: &str) -> io::Result<Self> {
        let value = value.trim();
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Use an SSH alias or [user@]host[:port], for example dev@build:2222",
            )
        };
        let (prefix, host) = match value.split_once('@') {
            Some((user, host)) if valid_name(user) => (format!("{user}@"), host),
            Some(_) => return Err(invalid()),
            None => (String::new(), value),
        };
        let (host, port) = if let Some(address) = host.strip_prefix('[') {
            let (ip, tail) = address.split_once(']').ok_or_else(invalid)?;
            if ip.parse::<std::net::Ipv6Addr>().is_err() {
                return Err(invalid());
            }
            let port = if tail.is_empty() {
                None
            } else {
                Some(tail.strip_prefix(':').ok_or_else(invalid)?)
            };
            (ip, port)
        } else if host.parse::<std::net::Ipv6Addr>().is_ok() {
            (host, None)
        } else {
            let (name, port) = host
                .split_once(':')
                .map_or((host, None), |(h, p)| (h, Some(p)));
            if !valid_name(name) {
                return Err(invalid());
            }
            (name, port)
        };
        let port = port
            .map(|s| {
                s.parse::<u16>()
                    .ok()
                    .filter(|p| *p != 0)
                    .ok_or_else(invalid)
            })
            .transpose()?;
        Ok(Self {
            destination: format!("{prefix}{host}"),
            port,
        })
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

impl TryFrom<String> for Target {
    type Error = io::Error;
    fn try_from(value: String) -> io::Result<Self> {
        value.parse()
    }
}

impl From<Target> for String {
    fn from(target: Target) -> Self {
        target.to_string()
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Some(port) = self.port else {
            return f.write_str(&self.destination);
        };
        if self.destination.contains(':') {
            let host = if let Some((user, host)) = self.destination.split_once('@') {
                write!(f, "{user}@")?;
                host
            } else {
                &self.destination
            };
            write!(f, "[{host}]:{port}")
        } else {
            write!(f, "{}:{port}", self.destination)
        }
    }
}

/// List concrete Host entries from the user's SSH config and its includes.
/// Leave host-key verification via known_hosts to OpenSSH.
pub fn discover() -> Vec<String> {
    std::env::home_dir()
        .map(|home| hosts(&home.join(".ssh")))
        .unwrap_or_default()
}

fn hosts(dir: &Path) -> Vec<String> {
    let mut names = BTreeSet::new();
    config(dir, &dir.join("config"), &mut BTreeSet::new(), &mut names);
    names.into_iter().collect()
}

fn read(path: &Path) -> Option<String> {
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > 4 * 1024 * 1024 {
        return None;
    }
    fs::read_to_string(path).ok()
}

fn config(dir: &Path, path: &Path, visited: &mut BTreeSet<PathBuf>, names: &mut BTreeSet<String>) {
    if visited.len() >= 128 || !visited.insert(path.to_path_buf()) {
        return;
    }
    let Some(contents) = read(path) else { return };
    for line in contents.lines() {
        let Some((key, rest)) = line.trim().split_once([' ', '\t', '=']) else {
            continue;
        };
        let Ok(values) = shell_words::split(rest.trim_start_matches([' ', '\t', '='])) else {
            continue;
        };
        for value in values {
            if key.eq_ignore_ascii_case("Host") && value.parse::<Target>().is_ok() {
                names.insert(value);
            } else if key.eq_ignore_ascii_case("Include") {
                let pattern = match value.strip_prefix("~/") {
                    Some(relative) => dir.parent().unwrap_or(dir).join(relative),
                    None => dir.join(value),
                };
                if let Ok(files) = glob::glob(&pattern.to_string_lossy()) {
                    for file in files.flatten().take(128) {
                        config(dir, &file, visited, names);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_come_only_from_ssh_config_and_its_includes() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        fs::write(
            tmp.path().join("known_hosts"),
            "|1|hash mac\n[box]:2222 key\n192.0.2.1 key\nold.example.org key\n",
        )?;
        assert!(hosts(tmp.path()).is_empty());
        fs::write(
            tmp.path().join("config"),
            "Host test * !exclude\n  HostName 192.0.2.2\nHost 192.0.2.3\nInclude *.conf\n",
        )?;
        fs::write(
            tmp.path().join("extra.conf"),
            "Include config\nHost=build test # comment\n",
        )?;
        assert_eq!(hosts(tmp.path()), ["192.0.2.3", "build", "test"]);
        Ok(())
    }

    #[test]
    fn manual_targets_accept_safe_destinations() -> io::Result<()> {
        for name in [
            "-F",
            "a@-oBad",
            "me;echo@box",
            "foo:0",
            "host\nhost",
            "foo@bar@host",
        ] {
            assert!(name.parse::<Target>().is_err());
        }
        for name in ["me@dev:2222", "user@[::1]:22", "4c8g_bj", "192.0.2.1:2222"] {
            let target: Target = name.parse()?;
            assert_eq!(target.to_string(), name);
            assert_eq!(
                serde_json::from_str::<Target>(&serde_json::to_string(&target)?)?,
                target
            );
        }
        Ok(())
    }
}
