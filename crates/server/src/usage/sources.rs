use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    path::{Path, PathBuf},
};

use ice::{config::ConfigFile, provider::instance::AntigravityAuth, runtime::resolve_path};
use ice_provider_acp::usage::Scope;
use serde::{Deserialize, Serialize};

use crate::provider::{
    antigravity, opencode, pi,
    registry::{self, ProviderDriver, ProviderInstanceConfig},
};

use super::Provider;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(super) enum Format {
    Jsonl,
    Database,
    LegacyMessage,
}

pub(super) struct Discovered {
    pub(super) sources: BTreeSet<Source>,
    pub(super) providers: BTreeSet<Provider>,
    pub(super) acp: BTreeMap<String, Scope>,
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(super) struct Source {
    pub(super) provider: Provider,
    pub(super) root: PathBuf,
    pub(super) format: Format,
}

pub(super) struct SourceFiles {
    pub(super) files: Vec<(PathBuf, fs::Metadata)>,
    pub(super) root_exists: bool,
    pub(super) skipped: usize,
    pub(super) partial: bool,
}

impl Source {
    pub(super) fn logical_root(&self) -> PathBuf {
        if self.format == Format::LegacyMessage
            && self.root.file_name().and_then(|name| name.to_str()) == Some("message")
            && let Some(storage) = self.root.parent()
            && storage.file_name().and_then(|name| name.to_str()) == Some("storage")
            && let Some(base) = storage.parent()
        {
            return base.to_path_buf();
        }
        self.root.clone()
    }

    pub(super) fn covers(&self, source: &Source, path: &Path) -> bool {
        self.provider == source.provider && self.format == source.format && self.contains_path(path)
    }

    pub(super) fn contains_path(&self, path: &Path) -> bool {
        if self.format == Format::Database {
            path.parent() == Some(self.root.as_path())
        } else {
            path.starts_with(&self.root)
        }
    }

    pub(super) fn files(&self) -> SourceFiles {
        let mut files = Vec::new();
        let mut pending = vec![self.root.clone()];
        let mut root_exists = false;
        let mut skipped = 0usize;
        let mut partial = false;
        while let Some(directory) = pending.pop() {
            let is_root = directory == self.root;
            let children = match fs::read_dir(&directory) {
                Ok(children) => {
                    if is_root {
                        root_exists = true;
                    }
                    children
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {
                    if is_root {
                        root_exists = self.root.exists();
                    }
                    skipped += 1;
                    partial = true;
                    continue;
                }
            };
            for child in children {
                let Ok(child) = child else {
                    skipped += 1;
                    partial = true;
                    continue;
                };
                let Ok(kind) = child.file_type() else {
                    skipped += 1;
                    partial = true;
                    continue;
                };
                if kind.is_dir() && self.format != Format::Database {
                    if self.provider == Provider::FreeHand
                        && !is_root
                        && (directory.parent() != Some(self.root.as_path())
                            || child.file_name() != "log")
                    {
                        continue;
                    }
                    if self.provider == Provider::Antigravity
                        && child
                            .file_name()
                            .to_str()
                            .is_some_and(|name| matches!(name, "chunks" | "media" | "scratch"))
                    {
                        continue;
                    }
                    pending.push(child.path());
                } else if kind.is_file() && self.matches(&child.path()) {
                    match child.metadata() {
                        Ok(metadata) => files.push((child.path(), metadata)),
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(_) => {
                            skipped += 1;
                            partial = true;
                        }
                    }
                }
            }
        }
        files.sort_by(|(a, _), (b, _)| a.cmp(b));
        SourceFiles {
            files,
            root_exists,
            skipped,
            partial,
        }
    }

    fn matches(&self, path: &Path) -> bool {
        match self.format {
            Format::Jsonl if self.provider == Provider::FreeHand => {
                path.file_name().is_some_and(|name| name == "journal.jsonl")
                    && path.parent().is_some_and(|parent| {
                        parent.ends_with("log")
                            && parent.parent().and_then(Path::parent) == Some(&self.root)
                    })
            }
            Format::Jsonl if self.provider == Provider::Antigravity => {
                path.file_name().and_then(|name| name.to_str()) == Some("transcript.jsonl")
            }
            Format::Jsonl => path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".jsonl") || name.ends_with(".jsonl.zst")),
            Format::LegacyMessage => {
                path.extension().and_then(|extension| extension.to_str()) == Some("json")
            }
            Format::Database => {
                path.file_stem()
                    .and_then(|stem| stem.to_str())
                    .is_some_and(|stem| stem == "opencode" || stem.starts_with("opencode-"))
                    && path.extension().and_then(|extension| extension.to_str()) == Some("db")
            }
        }
    }
}

pub(super) fn discover(
    userdata: &Path,
    config: &ConfigFile,
    used: &BTreeSet<String>,
    include_other: bool,
) -> io::Result<Discovered> {
    let configured = registry::configured_instances(config)?;
    let declared: BTreeSet<_> = configured.keys().cloned().collect();
    let instances = registry::with_builtins(configured);
    let home = resolve_path(Path::new("~")).ok();
    let mut sources = BTreeSet::new();
    let mut providers = BTreeSet::new();
    let mut acp = BTreeMap::new();
    let mut denied = BTreeSet::new();
    for (id, instance) in instances {
        if instance.driver == ProviderDriver::Claude
            && !instance.instance_settings().claude.usage_access
        {
            add_provider(
                &mut denied,
                Provider::Claude,
                home.as_deref(),
                Some(&instance),
            )?;
            continue;
        }
        let in_scope = used.contains(&id) && (!declared.contains(&id) || instance.enabled());
        if !include_other && !in_scope {
            continue;
        }
        let provider = Provider::for_driver(instance.driver, instance.command());
        if in_scope {
            providers.insert(provider);
        }
        match provider {
            Provider::Acp => {
                let scope = match instance
                    .options
                    .get("usage_scope")
                    .and_then(serde_json::Value::as_str)
                {
                    Some("prompt") => Scope::Prompt,
                    _ => Scope::Session,
                };
                acp.insert(id, scope);
                continue;
            }
            Provider::OpenCode => {
                add_managed_opencode(&mut sources, opencode::data_directory(userdata, &id))
            }
            Provider::Pi => push(
                &mut sources,
                provider,
                pi::session_directory(userdata, &id),
                Format::Jsonl,
            ),
            Provider::Antigravity => {
                let profile = antigravity::profile_path(userdata, &id);
                add_antigravity_profile(&mut sources, &profile);
                let uses_env_root = id == "antigravity"
                    && instance.instance_settings().antigravity_auth
                        == AntigravityAuth::GoogleAccount;
                if uses_env_root {
                    let root = antigravity::profile::active_root(userdata, &id, true);
                    add_antigravity_profile(&mut sources, &root);
                }
            }
            _ => {}
        }
        if include_other
            || matches!(
                provider,
                Provider::Codex | Provider::Claude | Provider::FreeHand
            )
        {
            add_provider(&mut sources, provider, home.as_deref(), Some(&instance))?;
        }
    }
    if include_other {
        for provider in Provider::READERS {
            if matches!(provider, Provider::Claude | Provider::Acp) {
                continue;
            }
            add_provider(&mut sources, provider, home.as_deref(), None)?;
        }
        for directory in data_directories(&userdata.join("opencode"))? {
            add_managed_opencode(&mut sources, directory);
        }
        for directory in data_directories(&userdata.join("providers").join("pi"))? {
            push(&mut sources, Provider::Pi, directory, Format::Jsonl);
        }
        for directory in antigravity_profiles(&userdata.join("providers").join("antigravity"))? {
            add_antigravity_profile(&mut sources, &directory);
        }
    }
    // Configured paths may be aliases or nested under another root.
    sources.retain(|source| {
        !denied.iter().any(|blocked| {
            source.provider == blocked.provider
                && (source.root.starts_with(&blocked.root)
                    || blocked.root.starts_with(&source.root))
        })
    });
    let all = sources.clone();
    sources.retain(|source| {
        source.format == Format::Database
            || !all.iter().any(|other| {
                other != source
                    && other.provider == source.provider
                    && other.format == source.format
                    && source.root.starts_with(&other.root)
            })
    });
    Ok(Discovered {
        sources,
        providers,
        acp,
    })
}

fn antigravity_profiles(root: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut directories = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            directories.push(entry.path());
        }
    }
    Ok(directories)
}

fn add_antigravity_profile(sources: &mut BTreeSet<Source>, root: &Path) {
    for app in [
        antigravity::profile::app_data_name(true),
        antigravity::profile::app_data_name(false),
    ] {
        push(
            sources,
            Provider::Antigravity,
            root.join(app).join("brain"),
            Format::Jsonl,
        );
    }
}

fn data_directories(root: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut directories = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| uuid::Uuid::parse_str(name).is_ok())
        {
            directories.push(entry.path());
        }
    }
    Ok(directories)
}

fn add_provider(
    sources: &mut BTreeSet<Source>,
    provider: Provider,
    home: Option<&Path>,
    instance: Option<&ProviderInstanceConfig>,
) -> io::Result<()> {
    let launch_settings = instance
        .filter(|i| i.driver.has_launch_settings())
        .map(|i| i.resolved_instance_settings())
        .transpose()?;
    let options = instance.map(|instance| &instance.options);
    let environment = |key: &str| -> Option<String> {
        if let Some(var) = launch_settings.as_ref().and_then(|settings| {
            settings.environment.iter().find(|v| {
                if cfg!(windows) {
                    v.name.eq_ignore_ascii_case(key)
                } else {
                    v.name == key
                }
            })
        }) {
            return if let Some(reference) = &var.secret {
                env::var(&reference.reference).ok()
            } else {
                Some(var.value.clone())
            };
        }
        options
            .and_then(|options| options.get("env"))
            .and_then(serde_json::Value::as_object)
            .and_then(|env| {
                env.iter()
                    .find(|(name, _)| {
                        if cfg!(windows) {
                            name.eq_ignore_ascii_case(key)
                        } else {
                            name.as_str() == key
                        }
                    })
                    .map(|(_, value)| value)
            })
            .and_then(|value| value.as_str())
            .map(str::to_owned)
            .or_else(|| env::var(key).ok())
    };
    let provider_home = environment(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|value| Path::new(value).is_absolute())
        .map(PathBuf::from);
    let path = |value: &str| resolve_history_path(value, provider_home.as_deref().or(home));
    let configured = |key: &str| {
        options
            .and_then(|options| options.get(key))
            .and_then(serde_json::Value::as_str)
            .and_then(path)
    };
    let from_env = |name| environment(name).as_deref().and_then(path);
    match provider {
        Provider::FreeHand => {
            let directory = from_env("FREEHAND_HOME").or_else(|| {
                provider_home
                    .as_deref()
                    .or(home)
                    .map(|home| home.join(".freehand"))
            });
            if let Some(directory) = directory {
                push(sources, provider, directory.join("sessions"), Format::Jsonl);
            }
        }
        Provider::Codex | Provider::Claude => {
            let (variable, default, child) = if provider == Provider::Codex {
                ("CODEX_HOME", ".codex", "sessions")
            } else {
                ("CLAUDE_CONFIG_DIR", ".claude", "projects")
            };
            let selected = launch_settings
                .as_ref()
                .and_then(|s| path(&s.claude.home_path))
                .or_else(|| configured("home_path"))
                .or_else(|| configured("homePath"))
                .or_else(|| from_env(variable))
                .or_else(|| {
                    provider_home
                        .as_deref()
                        .or(home)
                        .map(|home| home.join(default))
                });
            let stock = instance
                .is_none()
                .then(|| home.map(|home| home.join(default)))
                .flatten();
            for directory in [selected, stock].into_iter().flatten() {
                push(sources, provider, directory.join(child), Format::Jsonl);
            }
        }
        Provider::Pi => {
            let default = |home: &Path| home.join(".pi").join("agent").join("sessions");
            let selected = from_env("PI_CODING_AGENT_SESSION_DIR")
                .or_else(|| {
                    configured("agent_dir")
                        .or_else(|| from_env("PI_CODING_AGENT_DIR"))
                        .map(|dir| dir.join("sessions"))
                })
                .or_else(|| provider_home.as_deref().map(default));
            for directory in [home.map(default), selected].into_iter().flatten() {
                push(sources, provider, directory, Format::Jsonl);
            }
        }
        Provider::OpenCode => {
            if let Some(default) =
                home.map(|home| home.join(".local").join("share").join("opencode"))
            {
                add_opencode(sources, default);
            }
            let selected: Vec<_> = environment("OPENCODE_DATA_DIR")
                .iter()
                .flat_map(|value| value.split(','))
                .filter_map(path)
                .collect();
            if selected.is_empty() {
                if let Some(xdg) = environment("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .filter(|dir| dir.is_absolute())
                {
                    add_opencode(sources, xdg.join("opencode"));
                }
            } else {
                for directory in selected {
                    add_opencode(sources, directory);
                }
            }
        }
        Provider::Antigravity => {
            let selected = from_env("GEMINI_HOME").or_else(|| {
                provider_home
                    .as_deref()
                    .or(home)
                    .map(|home| home.join(".gemini"))
            });
            let stock = instance
                .is_none()
                .then(|| home.map(|home| home.join(".gemini")))
                .flatten();
            for directory in [selected, stock].into_iter().flatten() {
                add_antigravity_profile(sources, &directory);
            }
        }
        _ => {}
    }
    Ok(())
}

fn add_opencode(sources: &mut BTreeSet<Source>, directory: PathBuf) {
    push(
        sources,
        Provider::OpenCode,
        directory.join("storage").join("message"),
        Format::LegacyMessage,
    );
    push(sources, Provider::OpenCode, directory, Format::Database);
}

fn add_managed_opencode(sources: &mut BTreeSet<Source>, directory: PathBuf) {
    add_opencode(sources, directory.join("data").join("opencode"));
    push(sources, Provider::OpenCode, directory, Format::Database);
}

fn resolve_history_path(value: &str, home: Option<&Path>) -> Option<PathBuf> {
    let path = Path::new(value.trim());
    if let Ok(relative) = path.strip_prefix("~")
        && let Some(home) = home
    {
        return Some(home.join(relative));
    }
    if path.as_os_str().is_empty() {
        return None;
    }
    resolve_path(path).ok()
}

fn push(sources: &mut BTreeSet<Source>, provider: Provider, root: PathBuf, format: Format) {
    sources.insert(Source {
        provider,
        root: fs::canonicalize(&root).unwrap_or(root),
        format,
    });
}
