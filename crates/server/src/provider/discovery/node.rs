use super::*;
use node_semver::{Range, Version};

impl Executable {
    /// An npm shim found in Explorer's PATH can point at the same script as the
    /// terminal while picking an older Node. Honor the installed package's engines.
    pub(crate) async fn node_for_package(
        &mut self,
        entry: &Path,
        package_root: &Path,
        preferred: Option<PathBuf>,
    ) -> io::Result<PathBuf> {
        let name = if cfg!(windows) { "node.exe" } else { "node" };
        let first = match preferred {
            Some(path) => path,
            None => self.dependency(name).await?,
        };
        let requirement = entry
            .ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(package_root))
            .find_map(|dir| {
                let manifest: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(dir.join("package.json")).ok()?).ok()?;
                manifest["engines"]["node"].as_str().map(str::to_owned)
            });
        let Some(requirement) = requirement else {
            return Ok(first);
        };
        let range = Range::parse(&requirement)
            .map_err(|_| io::Error::other("Invalid engines.node in provider package.json"))?;
        let mut tried = std::collections::HashSet::new();
        if compatible(&first, &range, &mut tried).await {
            self.prepend_node(&first)?;
            return Ok(first);
        }

        let mut paths: Vec<_> = env::split_paths(&self.path).collect();
        #[cfg(windows)]
        windows::append_install_paths(&mut paths);
        #[cfg(unix)]
        unix::append_install_paths(&mut paths);
        for dir in paths.iter().filter(|dir| dir.is_absolute()) {
            let node = dir.join(name);
            if compatible(&node, &range, &mut tried).await {
                self.prepend_node(&node)?;
                return Ok(node);
            }
        }
        #[cfg(windows)]
        let shells = windows::shells(&paths);
        #[cfg(unix)]
        let shells = unix::shells();
        for shell in shells {
            let snapshot = {
                let mut cache = SHELLS.lock().await;
                shell_snapshot(&mut cache, &shell).await.cloned()
            };
            if let Some(snapshot) = snapshot {
                for dir in env::split_paths(&snapshot.path).filter(|dir| dir.is_absolute()) {
                    let node = dir.join(name);
                    if compatible(&node, &range, &mut tried).await {
                        self.shell.variables.extend(snapshot.variables);
                        self.prepend_node(&node)?;
                        return Ok(node);
                    }
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "The installed provider requires Node {requirement}. No compatible Node was found in PATH, shell profiles or installation directories."
            ),
        ))
    }

    fn prepend_node(&mut self, node: &Path) -> io::Result<()> {
        if let Some(parent) = node.parent() {
            self.path = env::join_paths(
                std::iter::once(parent.to_owned())
                    .chain(env::split_paths(&self.path).filter(|dir| dir != parent)),
            )
            .map_err(io::Error::other)?;
        }
        Ok(())
    }
}

async fn compatible(
    node: &Path,
    range: &Range,
    tried: &mut std::collections::HashSet<PathBuf>,
) -> bool {
    if !node.is_file() || !tried.insert(node.to_owned()) {
        return false;
    }
    let Some(output) = capture_output(node, &["--version"]).await else {
        return false;
    };
    std::str::from_utf8(&output)
        .ok()
        .and_then(|s| Version::parse(s.trim().trim_start_matches('v')).ok())
        .is_some_and(|v| range.satisfies(&v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn installed_package_engine_rejects_an_incompatible_first_node() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::write(
            root.path().join("package.json"),
            br#"{"engines":{"node":">=18"}}"#,
        )?;
        #[cfg(windows)]
        let old = {
            let old = root.path().join("old.cmd");
            std::fs::write(&old, "@echo v12.0.0\r\n")?;
            old
        };
        #[cfg(unix)]
        let old = {
            use std::os::unix::fs::PermissionsExt;
            let old = root.path().join("old");
            std::fs::write(&old, "#!/bin/sh\necho v12.0.0\n")?;
            std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o700))?;
            old
        };
        let name = if cfg!(windows) { "node.exe" } else { "node" };
        let mut cli = resolve(Path::new(name), None, &["exe"]).await?;
        let node = cli
            .node_for_package(&root.path().join("cli.js"), root.path(), Some(old.clone()))
            .await?;
        assert_ne!(node, old);
        assert_eq!(env::split_paths(&cli.path).next().as_deref(), node.parent());
        Ok(())
    }
}
