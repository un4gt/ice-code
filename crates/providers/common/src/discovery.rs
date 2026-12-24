use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use tokio::{io::AsyncReadExt, process::Command, sync::Mutex, time::timeout};

mod node;
#[cfg(windows)]
mod registry;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ShellEnvironment {
    path: OsString,
    variables: BTreeMap<String, String>,
    #[cfg(windows)]
    aliases: BTreeMap<String, PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Executable {
    pub program: PathBuf,
    pub path: OsString,
    pub source: String,
    shell: ShellEnvironment,
}

impl Executable {
    pub fn report(&self, runtime: &mut ice::provider::ProviderRuntime) {
        runtime.resolved_path = Some(self.program.clone());
        runtime.discovery_source = Some(self.source.clone());
    }

    pub async fn dependency(&mut self, name: &str) -> io::Result<PathBuf> {
        let dependency = resolve(Path::new(name), Some(&self.path), &["exe"]).await?;
        self.path = dependency.path;
        for (key, value) in dependency.shell.variables {
            self.shell.variables.entry(key).or_insert(value);
        }
        Ok(dependency.program)
    }

    pub fn apply(&self, command: &mut Command) {
        // A normalized npm launcher can already have prepended its native helpers to PATH.
        if !command
            .as_std()
            .get_envs()
            .any(|(key, _)| key.eq_ignore_ascii_case("PATH"))
        {
            command.env("PATH", &self.path);
        }
        command.envs(&self.shell.variables);
    }
}

// Cache shell initialization, never a winning CLI: every launch checks PATH order again.
static SHELLS: Mutex<BTreeMap<PathBuf, Option<ShellEnvironment>>> =
    Mutex::const_new(BTreeMap::new());

static REVISION: AtomicU64 = AtomicU64::new(0);

pub fn revision() -> u64 {
    REVISION.load(Ordering::Acquire)
}

pub async fn refresh() {
    SHELLS.lock().await.clear();
    #[cfg(windows)]
    windows::clear_mcp_cache().await;
    REVISION.fetch_add(1, Ordering::Release);
}

#[cfg(windows)]
pub use windows::apply_codex_profile;

pub async fn resolve(
    program: &Path,
    path_override: Option<&OsStr>,
    extensions: &[&str],
) -> io::Result<Executable> {
    resolve_with_extensions(program, path_override, extensions, None).await
}

pub async fn resolve_with_extensions(
    program: &Path,
    path_override: Option<&OsStr>,
    extensions: &[&str],
    pathext: Option<&str>,
) -> io::Result<Executable> {
    #[cfg(windows)]
    let ordered = windows::extensions(extensions, pathext);
    #[cfg(windows)]
    let extensions = ordered.iter().map(String::as_str).collect::<Vec<_>>();
    #[cfg(windows)]
    let extensions = extensions.as_slice();
    #[cfg(not(windows))]
    let _ = pathext;
    if program.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Empty executable path",
        ));
    }
    let inherited = path_override
        .map(OsStr::to_owned)
        .unwrap_or_else(|| env::var_os("PATH").unwrap_or_default());
    if program.components().count() != 1 || program.is_absolute() {
        let program = std::path::absolute(program)?;
        if !program.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("Executable not found at {}", program.display()),
            ));
        }
        return Ok(Executable {
            program,
            path: inherited,
            source: "configured path".into(),
            shell: ShellEnvironment::default(),
        });
    }
    let mut paths = Vec::new();
    append_paths(&mut paths, env::split_paths(&inherited));
    if let Some(program) = find(&paths, program, extensions) {
        return Ok(Executable {
            program,
            path: inherited,
            source: "PATH".into(),
            shell: ShellEnvironment::default(),
        });
    }

    #[cfg(windows)]
    windows::append_install_paths(&mut paths);
    #[cfg(unix)]
    unix::append_install_paths(&mut paths);
    if let Some(found) = find(&paths, program, extensions) {
        return located(
            found,
            &paths,
            ShellEnvironment::default(),
            "installation paths".into(),
        );
    }

    #[cfg(windows)]
    let shells = windows::shells(&paths);
    #[cfg(unix)]
    let shells = unix::shells();
    resolve_from_shells(program, &paths, extensions, shells, &SHELLS).await
}

async fn resolve_from_shells(
    program: &Path,
    paths: &[PathBuf],
    extensions: &[&str],
    shells: Vec<PathBuf>,
    snapshots: &Mutex<BTreeMap<PathBuf, Option<ShellEnvironment>>>,
) -> io::Result<Executable> {
    let mut cache = snapshots.lock().await;
    #[cfg(unix)]
    let mut inaccessible = paths.iter().any(|dir| dir.join(program).is_file());
    for shell in shells {
        if let Some(snapshot) = shell_snapshot(&mut cache, &shell).await {
            let mut merged = paths.to_vec();
            append_paths(&mut merged, env::split_paths(&snapshot.path));
            #[cfg(unix)]
            {
                inaccessible |= merged.iter().any(|dir| dir.join(program).is_file());
            }
            #[cfg(windows)]
            if let Some(found) = program
                .to_str()
                .and_then(|name| snapshot.aliases.get(&name.to_ascii_lowercase()))
                && found.is_absolute()
                && found.is_file()
                && found.extension().is_some_and(|ext| {
                    extensions
                        .iter()
                        .any(|allowed| ext.eq_ignore_ascii_case(allowed))
                })
            {
                return located(
                    found.clone(),
                    &merged,
                    snapshot.clone(),
                    shell.display().to_string(),
                );
            }
            if let Some(found) = find(&merged, program, extensions) {
                return located(
                    found,
                    &merged,
                    snapshot.clone(),
                    shell.display().to_string(),
                );
            }
        }
    }
    #[cfg(unix)]
    if inaccessible {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} was found but is not executable", program.display()),
        ));
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "{} was not found in the runtime environment",
            program.display()
        ),
    ))
}

async fn shell_snapshot<'a>(
    cache: &'a mut BTreeMap<PathBuf, Option<ShellEnvironment>>,
    shell: &Path,
) -> Option<&'a ShellEnvironment> {
    if !cache.contains_key(shell) {
        #[cfg(windows)]
        let snapshot = windows::capture(shell).await;
        #[cfg(unix)]
        let snapshot = unix::capture(shell).await;
        cache.insert(shell.to_owned(), snapshot);
    }
    cache.get(shell)?.as_ref()
}

fn located(
    program: PathBuf,
    paths: &[PathBuf],
    shell: ShellEnvironment,
    source: String,
) -> io::Result<Executable> {
    Ok(Executable {
        program,
        path: env::join_paths(paths).map_err(io::Error::other)?,
        shell,
        source,
    })
}

fn append_paths(paths: &mut Vec<PathBuf>, entries: impl IntoIterator<Item = PathBuf>) {
    for path in entries {
        if path.is_absolute() && !paths.contains(&path) {
            paths.push(path);
        }
    }
}

pub(super) fn find(paths: &[PathBuf], program: &Path, extensions: &[&str]) -> Option<PathBuf> {
    #[cfg(not(windows))]
    let _ = extensions;
    for dir in paths {
        let candidate = dir.join(program);
        #[cfg(windows)]
        {
            if program.extension().is_some() {
                if candidate.is_file() {
                    return Some(candidate);
                }
            } else {
                for ext in extensions {
                    let file = candidate.with_extension(ext);
                    if file.is_file() {
                        return Some(file);
                    }
                }
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if candidate
                .metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            {
                return Some(candidate);
            }
        }
    }
    None
}

async fn capture_output(shell: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let mut command = Command::new(shell);
    #[cfg(unix)]
    command.process_group(0);
    capture_command(command.args(args)).await
}

async fn capture_command(command: &mut Command) -> Option<Vec<u8>> {
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let mut child = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    #[cfg(windows)]
    let _tree = match crate::process_tree::ProcessTree::attach(&child) {
        Ok(tree) => tree,
        Err(_) => {
            let _ = child.kill().await;
            return None;
        }
    };
    #[cfg(unix)]
    let group = child
        .id()
        .and_then(|pid| i32::try_from(pid).ok())
        .and_then(rustix::process::Pid::from_raw);
    let mut stdout = child.stdout.take()?.take(256 * 1024 + 1);
    let mut bytes = Vec::new();
    let result = timeout(Duration::from_secs(5), async {
        let (status, _) = tokio::try_join!(child.wait(), stdout.read_to_end(&mut bytes))?;
        io::Result::Ok(status.success() && bytes.len() <= 256 * 1024)
    })
    .await;
    #[cfg(unix)]
    if let Some(group) = group {
        let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
    if matches!(result, Ok(Ok(true))) {
        Some(bytes)
    } else {
        let _ = child.start_kill();
        let _ = child.wait().await;
        None
    }
}

/// Resolve only the names requested by this provider. Never modify the server
/// environment or cache credentials across launches.
pub async fn apply_shell_env(command: &mut Command, names: &[String]) -> io::Result<()> {
    let mut missing = Vec::new();
    for name in names {
        if name.is_empty()
            || name.starts_with(|ch: char| ch.is_ascii_digit())
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid variable name in shell_env",
            ));
        }
        let explicit = command.as_std().get_envs().find(|(key, _)| {
            if cfg!(windows) {
                key.eq_ignore_ascii_case(name)
            } else {
                key == &OsStr::new(name)
            }
        });
        if let Some((_, value)) = explicit {
            if value.is_none_or(OsStr::is_empty) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Empty provider variable {name}"),
                ));
            }
        } else if env::var_os(name).is_none_or(|value| value.is_empty()) && !missing.contains(name)
        {
            missing.push(name.clone());
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    #[cfg(unix)]
    let mut values = unix::read_shell_variables(&missing)
        .await
        .unwrap_or_default();
    #[cfg(windows)]
    let mut values = windows::read_shell_variables(&missing).await;
    for name in missing {
        let Some(value) = values.remove(&name).filter(|value| !value.is_empty()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Missing provider variable {name}. Export it in your shell or set it in the provider environment."
                ),
            ));
        };
        command.env(name, value);
    }
    Ok(())
}

pub fn apply_environment(
    settings: &ice::provider::instance::Settings,
    command: &mut Command,
) -> io::Result<()> {
    settings.validate()?;
    let overrides = settings
        .environment
        .iter()
        .map(|var| {
            let value = if let Some(reference) = &var.secret {
                let inherited = command
                    .as_std()
                    .get_envs()
                    .find(|(key, _)| {
                        if cfg!(windows) {
                            key.eq_ignore_ascii_case(&reference.reference)
                        } else {
                            key == &std::ffi::OsStr::new(&reference.reference)
                        }
                    })
                    .and_then(|(_, v)| v.map(ToOwned::to_owned))
                    .or_else(|| env::var_os(&reference.reference));
                inherited.ok_or_else(|| {
                    io::Error::other(format!("Missing environment reference for {}", var.name))
                })?
            } else {
                std::ffi::OsString::from(&var.value)
            };
            Ok::<_, io::Error>((&var.name, value))
        })
        .collect::<io::Result<Vec<_>>>()?;
    command.envs(overrides);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shell_env_validates_names_and_preserves_provider_overrides() -> io::Result<()> {
        let mut command = Command::new("unused");
        command.env("CUSTOM_PROVIDER_KEY", "explicit");
        apply_shell_env(&mut command, &["CUSTOM_PROVIDER_KEY".into()]).await?;
        assert!(command.as_std().get_envs().any(|(key, value)| {
            key == "CUSTOM_PROVIDER_KEY" && value == Some(OsStr::new("explicit"))
        }));
        for invalid in ["", "1INVALID", "A=B", "X; false", "A$(id)", "A\nB"] {
            let error = apply_shell_env(&mut command, &[invalid.to_owned()])
                .await
                .expect_err("invalid names must be rejected before running a shell");
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(error.to_string(), "Invalid variable name in shell_env");
        }
        Ok(())
    }

    #[tokio::test]
    async fn installing_a_higher_priority_binary_changes_the_next_launch() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let first = tmp.path().join("first installation");
        let second = tmp.path().join("second installation");
        std::fs::create_dir(&first)?;
        std::fs::create_dir(&second)?;
        let name = if cfg!(windows) {
            "fake-provider.exe"
        } else {
            "fake-provider"
        };
        let path = env::join_paths([&first, &second]).map_err(io::Error::other)?;
        let install = |dir: &Path| -> io::Result<()> {
            std::fs::write(dir.join(name), [])?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o700))?;
            }
            Ok(())
        };
        install(&second)?;
        assert_eq!(
            resolve(Path::new(name), Some(&path), &["exe"])
                .await?
                .program,
            second.join(name)
        );
        install(&first)?;
        assert_eq!(
            resolve(Path::new(name), Some(&path), &["exe"])
                .await?
                .program,
            first.join(name)
        );
        Ok(())
    }
}
