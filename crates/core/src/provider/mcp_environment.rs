//! Environment references in the user's Codex MCP configuration.
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fmt, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::ConfigFile;

pub fn codex_home() -> Option<PathBuf> {
    env::var_os("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|home| home.join(".codex")))
}

pub fn referenced_names(home: &Path) -> io::Result<BTreeSet<String>> {
    let servers = ConfigFile::new(home.join("config.toml"))
        .read_section::<BTreeMap<String, Value>>("mcp_servers")
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                "Could not read MCP environment references from Codex config.toml",
            )
        })?;
    let mut names = BTreeSet::new();
    for server in servers.iter().flat_map(|servers| servers.values()) {
        if server["enabled"] == false {
            continue;
        }
        let bearer = server["bearer_token_env_var"].as_str().into_iter();
        let headers = server["env_http_headers"]
            .as_object()
            .into_iter()
            .flat_map(|headers| headers.values().filter_map(Value::as_str));
        let stdio = server["env_vars"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.as_str().or_else(|| entry["name"].as_str()));
        for name in bearer.chain(headers).chain(stdio) {
            if !name.is_empty() && !name.contains(['=', '\0']) {
                names.insert(name.to_owned());
            }
        }
    }
    Ok(names)
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct McpEnvironment(pub BTreeMap<String, String>);

impl fmt::Debug for McpEnvironment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl McpEnvironment {
    pub fn from_process() -> Self {
        let names = codex_home()
            .and_then(|home| referenced_names(&home).ok())
            .unwrap_or_default();
        Self(
            names
                .into_iter()
                .filter_map(|name| env::var(&name).ok().map(|value| (name, value)))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_named_variables_from_enabled_mcp_servers_are_collected() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        std::fs::write(
            home.path().join("config.toml"),
            r#"
[mcp_servers.remote]
bearer_token_env_var = "BEARER"
env_http_headers = { X-Auth = "HEADER" }
[mcp_servers.local]
env_vars = ["STDIO", { name = "ALSO_STDIO" }, "", "INVALID=NAME"]
env = { LITERAL = "unrelated" }
[mcp_servers.disabled]
enabled = false
bearer_token_env_var = "DISABLED"
"#,
        )?;
        assert_eq!(
            referenced_names(home.path())?,
            ["ALSO_STDIO", "BEARER", "HEADER", "STDIO"]
                .map(str::to_owned)
                .into()
        );
        Ok(())
    }
}
