use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use ice::workspace;
use serde_json::Value;

const MAX_FOLDERS: usize = 128;

pub(crate) fn discover(root: &Path) -> BTreeMap<String, String> {
    let Ok(root) = workspace::open_directory(root, root, false) else {
        return BTreeMap::new();
    };
    let ice_config = root.join("ice.json");
    let settings = if ice_config.exists() {
        read_settings(&ice_config)
    } else {
        read_settings(&root.join("t3.json"))
    }
    .unwrap_or_default();
    let ignored: Vec<_> = settings["ignoreRepositories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|path| root.join(path))
        .map(|path| workspace::open_directory(&path, &root, false).unwrap_or(path))
        .collect();
    if ignored.iter().any(|entry| root.starts_with(entry)) {
        return BTreeMap::new();
    }
    let children = children(&root);
    let mut found = BTreeMap::new();
    if let Some(paths) = code_workspace_folders(&root) {
        for (path, name) in paths {
            add(&root, &path, name, &ignored, &mut found);
        }
    }
    for path in children {
        if found.len() >= MAX_FOLDERS {
            break;
        }
        if path.join(".git").exists() {
            add(&root, &path, None, &ignored, &mut found);
        } else if workspace::open_directory(&path, &root, false)
            .is_ok_and(|path| path != root && path.starts_with(&root))
        {
            for nested in self::children(&path) {
                add(&root, &nested, None, &ignored, &mut found);
            }
        }
    }
    found
}

fn read_settings(path: &Path) -> Option<Value> {
    serde_json::from_reader(File::open(path).ok()?.take(1_048_576)).ok()
}

fn code_workspace_folders(root: &Path) -> Option<Vec<(PathBuf, Option<String>)>> {
    let first = fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "code-workspace")
        })
        .min()?;
    let document = read_settings(&first)?;
    Some(
        document["folders"]
            .as_array()?
            .iter()
            .filter_map(|folder| {
                let path = folder["path"].as_str()?.trim();
                if path.is_empty() {
                    return None;
                }
                let name = folder["name"].as_str().map(str::to_owned);
                Some((root.join(path), name))
            })
            .collect(),
    )
}

fn children(root: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<_> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| !name.starts_with('.') && name != "node_modules")
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
        })
        .map(|entry| entry.path())
        .collect();
    folders.sort_unstable();
    folders
}

fn add(
    root: &Path,
    path: &Path,
    preferred_name: Option<String>,
    ignored: &[PathBuf],
    found: &mut BTreeMap<String, String>,
) {
    if found.len() >= MAX_FOLDERS || !path.join(".git").is_dir() {
        return;
    }
    let Ok(real) = workspace::open_directory(path, root, false) else {
        return;
    };
    if real == root
        || !real.starts_with(root)
        || ignored.iter().any(|entry| real.starts_with(entry))
    {
        return;
    }
    let Some(path) = real.to_str().map(str::to_owned) else {
        return;
    };
    let name = preferred_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| real.file_name().and_then(|name| name.to_str()))
        .unwrap_or(&path);
    let name = name.chars().take(128).collect();
    found.entry(path).or_insert(name);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_nested_git_roots_and_keeps_workspace_names() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        for folder in [
            "direct",
            "packages/nested",
            "ignored",
            "node_modules/dependency",
        ] {
            fs::create_dir_all(root.join(folder))?;
            git2::Repository::init(root.join(folder)).map_err(std::io::Error::other)?;
        }
        fs::write(
            root.join("ice.json"),
            br#"{"ignoreRepositories":["ignored"]}"#,
        )?;
        fs::write(
            root.join("project.code-workspace"),
            br#"{"folders":[{"path":"packages/nested","name":"Named repository"}]}"#,
        )?;
        let folders = discover(root);
        assert_eq!(folders.len(), 2);
        assert!(folders.values().any(|name| name == "direct"));
        assert!(folders.values().any(|name| name == "Named repository"));
        Ok(())
    }

    #[test]
    fn falls_back_to_legacy_t3_json_ignore_rules_when_ice_json_is_absent() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        for folder in ["kept", "ignored"] {
            fs::create_dir_all(root.join(folder))?;
            git2::Repository::init(root.join(folder)).map_err(std::io::Error::other)?;
        }
        fs::write(
            root.join("t3.json"),
            br#"{"ignoreRepositories":["ignored"]}"#,
        )?;
        let folders = discover(root);
        assert_eq!(folders.len(), 1);
        assert!(folders.values().any(|name| name == "kept"));

        fs::write(root.join("ice.json"), br#"{"ignoreRepositories":["kept"]}"#)?;
        let folders = discover(root);
        assert_eq!(folders.len(), 1);
        assert!(folders.values().any(|name| name == "ignored"));
        Ok(())
    }
}
