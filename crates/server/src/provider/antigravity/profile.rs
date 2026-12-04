use super::safe_path;
use ring::digest::{SHA256, digest};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub(super) fn environment_root() -> Option<PathBuf> {
    std::env::var_os("GEMINI_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".gemini")))
}

pub(crate) fn active_root(userdata: &Path, id: &str, environment_auth: bool) -> PathBuf {
    if environment_auth && let Some(root) = environment_root() {
        return root;
    }
    super::profile_path(userdata, id)
}

pub(crate) fn app_data_name(environment_auth: bool) -> &'static str {
    if environment_auth {
        "antigravity-cli"
    } else {
        "antigravity-acp"
    }
}

const FILES: [&str; 4] = [
    "AGENTS.md",
    "GEMINI.md",
    "config/skills.json",
    "config/mcp_config.json",
];

// Refresh only files previously copied by Ice. Keep profile-local changes and never import auth settings.
pub(super) fn sync(profile: &Path, gemini: &Path) -> io::Result<()> {
    let file = profile.join(".ice-config-copies.json");
    safe_path(&file)?;
    safe_path(&profile.join("config"))?;
    let mut copies: BTreeMap<String, String> = match fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
        Err(e) => return Err(e),
    };
    let before = copies.clone();
    for name in FILES {
        let target = profile.join(name);
        safe_path(&target)?;
        let old = read(&target)?;
        let fingerprint = |bytes: &[u8]| hex::encode(digest(&SHA256, bytes).as_ref());
        if let Some(data) = &old
            && !data.is_empty()
            && copies.get(name) != Some(&fingerprint(data))
        {
            copies.remove(name);
            continue;
        }
        if let Some(source) = read(&gemini.join(name))? {
            if old.as_ref() != Some(&source) {
                let parent = target
                    .parent()
                    .ok_or_else(|| io::Error::other("Invalid profile file"))?;
                fs::create_dir_all(parent)?;
                let tmp = tempfile::NamedTempFile::new_in(parent)?;
                fs::write(tmp.path(), &source)?;
                tmp.persist(&target).map_err(|e| e.error)?;
            }
            copies.insert(name.into(), fingerprint(&source));
        } else if copies.remove(name).is_some() && old.is_some() {
            fs::remove_file(&target)?;
        }
    }
    if before != copies {
        let tmp = tempfile::NamedTempFile::new_in(profile)?;
        serde_json::to_writer(tmp.as_file(), &copies)?;
        tmp.persist(file).map_err(|e| e.error)?;
    }
    Ok(())
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::metadata(path) {
        Ok(info) if !info.is_file() || info.len() > 1024 * 1024 => {
            Err(io::Error::other("Invalid Antigravity configuration file"))
        }
        Ok(_) => fs::read(path).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) fn helpers_allowed(profile: &Path) -> bool {
    [("hooks.json", "hooks"), ("mcp_config.json", "mcpServers")]
        .iter()
        .all(
            |(name, key)| match read(&profile.join("config").join(name)) {
                Ok(None) => true,
                Ok(Some(bytes)) if bytes.len() > 64_000 => false,
                Ok(Some(bytes)) if bytes.iter().all(u8::is_ascii_whitespace) => true,
                Ok(Some(bytes)) if bytes.len() <= 64000 => serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .is_some_and(|v| {
                        v.get(*key)
                            .unwrap_or(&v)
                            .as_object()
                            .is_some_and(|o| o.is_empty())
                    }),
                _ => false,
            },
        )
}
