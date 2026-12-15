use std::{
    env, fs, io,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

use super::{
    MARKER, MOVED_MESSAGE, PathSetup, Paths, Snapshot, is_managed_shim, write_file_atomic,
};

struct ShellProfile {
    display_file: String,
    file: PathBuf,
    line: String,
}

fn shim_path(paths: &Paths) -> PathBuf {
    paths.bin_dir.join("ice")
}

fn copied_cli_path(paths: &Paths) -> PathBuf {
    paths.bin_dir.join("ice-bin")
}

fn user_candidates(home: &Path) -> [PathBuf; 2] {
    [home.join(".local/bin"), home.join("bin")]
}

fn path_entries() -> Vec<PathBuf> {
    env::var_os("PATH")
        .map(|value| env::split_paths(&value).collect())
        .unwrap_or_default()
}

fn normalize_dir(path: &Path) -> String {
    path.to_string_lossy().trim_end_matches('/').to_owned()
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && (meta.permissions().mode() & 0o111) != 0)
}

fn is_our_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
        && is_managed_shim(path)
}

fn leads_to_our_shim(link: &Path, expected_shim: &Path) -> bool {
    fs::read_link(link).is_ok_and(|target| target == expected_shim)
}

fn runs_our_shim(candidate: &Path, expected_shim: &Path) -> bool {
    let Ok(resolved) = fs::canonicalize(candidate) else {
        return false;
    };
    let Ok(ours) = fs::canonicalize(expected_shim) else {
        return false;
    };
    resolved == ours && is_managed_shim(candidate)
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn render_posix_shim(
    executable: &Path,
    shim: &Path,
    base_dir: &Path,
    desktop_exe: Option<&Path>,
) -> String {
    let mut lines = vec![
        "#!/bin/sh".to_owned(),
        format!("# {MARKER}"),
        format!(
            "export ICE_CLI_PATH={}",
            shell_quote(&shim.to_string_lossy())
        ),
        format!("home={}", shell_quote(&base_dir.to_string_lossy())),
        "export ICE_HOME=\"${ICE_HOME:-$home}\"".to_owned(),
    ];
    if let Some(desktop) = desktop_exe {
        lines.push(format!(
            "export ICE_DESKTOP_EXE=\"${{ICE_DESKTOP_EXE:-{}}}\"",
            shell_quote(&desktop.to_string_lossy())
        ));
    }
    lines.push(format!(
        "cli={}",
        shell_quote(&executable.to_string_lossy())
    ));
    lines.push("if [ ! -x \"$cli\" ]; then".to_owned());
    lines.push(format!("  echo {} >&2", shell_quote(MOVED_MESSAGE)));
    lines.push("  exit 127".to_owned());
    lines.push("fi".to_owned());
    lines.push("exec \"$cli\" \"$@\"".to_owned());
    lines.push(String::new());
    lines.join("\n")
}

fn copy_executable_atomic(source: &Path, target: &Path) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::Builder::new()
        .prefix(".ice-bin-")
        .tempfile_in(dir)?;
    let mut input = fs::File::open(source)?;
    io::copy(&mut input, temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o755))?;
    temp.persist(target).map_err(|error| error.error)?;
    Ok(())
}

fn ensure_shim(paths: &Paths) -> Result<PathBuf, String> {
    let Some(bundled_cli) = paths.bundled_cli.as_deref() else {
        return Err("No bundled `ice` executable was found beside Ice Code Desktop.".into());
    };
    let shim = shim_path(paths);
    let appimage = env::var_os("APPIMAGE")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let target_cli = if appimage.is_some() {
        // AppImage mount paths are ephemeral; copy the standalone CLI binary beside the shim.
        let stable_cli = copied_cli_path(paths);
        let needs_copy = fs::metadata(&stable_cli).ok().map(|m| m.len())
            != fs::metadata(bundled_cli).ok().map(|m| m.len());
        if needs_copy || !is_executable_file(&stable_cli) {
            copy_executable_atomic(bundled_cli, &stable_cli)
                .map_err(|error| format!("Could not copy {}: {error}", stable_cli.display()))?;
        }
        stable_cli
    } else {
        bundled_cli.to_path_buf()
    };
    let desktop_launch = appimage.as_deref().or(paths.desktop_exe.as_deref());
    let content = render_posix_shim(&target_cli, &shim, &paths.base_dir, desktop_launch);
    if fs::read_to_string(&shim).ok().as_deref() != Some(content.as_str()) {
        write_file_atomic(&shim, content.as_bytes())
            .map_err(|error| format!("Could not write {}: {error}", shim.display()))?;
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755))
            .map_err(|error| format!("Could not mark {} executable: {error}", shim.display()))?;
    }
    Ok(shim)
}

fn first_on_path() -> Option<PathBuf> {
    for directory in path_entries() {
        let candidate = directory.join("ice");
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn find_installed_link(home: &Path) -> Option<PathBuf> {
    for directory in user_candidates(home) {
        let link = directory.join("ice");
        if is_our_link(&link) {
            return Some(link);
        }
    }
    None
}

fn shell_profile(home: &Path, installed_link: &Path) -> Option<ShellProfile> {
    let dir = installed_link.parent()?;
    let rel = dir
        .strip_prefix(home)
        .ok()
        .map(|suffix| format!("$HOME/{}", suffix.to_string_lossy()))
        .unwrap_or_else(|| dir.to_string_lossy().into_owned());
    let shell = env::var("SHELL").unwrap_or_default();
    let shell_name = Path::new(&shell)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("sh");

    match shell_name {
        "fish" => {
            let config_home = env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from);
            let (display_file, file) = match config_home {
                Some(base) => {
                    let file = base.join("fish/config.fish");
                    (file.to_string_lossy().into_owned(), file)
                }
                None => (
                    "~/.config/fish/config.fish".to_owned(),
                    home.join(".config/fish/config.fish"),
                ),
            };
            Some(ShellProfile {
                display_file,
                file,
                line: format!("fish_add_path \"{rel}\""),
            })
        }
        "zsh" => {
            let zdotdir = env::var_os("ZDOTDIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from);
            let (display_file, file) = match zdotdir {
                Some(base) => {
                    let file = base.join(".zshrc");
                    (file.to_string_lossy().into_owned(), file)
                }
                None => ("~/.zshrc".to_owned(), home.join(".zshrc")),
            };
            Some(ShellProfile {
                display_file,
                file,
                line: format!("export PATH=\"{rel}:$PATH\""),
            })
        }
        "bash" => Some(ShellProfile {
            display_file: "~/.bashrc".to_owned(),
            file: home.join(".bashrc"),
            line: format!("export PATH=\"{rel}:$PATH\""),
        }),
        _ => Some(ShellProfile {
            display_file: "~/.profile".to_owned(),
            file: home.join(".profile"),
            line: format!("export PATH=\"{rel}:$PATH\""),
        }),
    }
}

fn profile_has_line(profile: &ShellProfile) -> bool {
    fs::read_to_string(&profile.file)
        .is_ok_and(|content| content.lines().any(|line| line.trim() == profile.line))
}

fn folder_on_path(installed_link: &Path) -> bool {
    let Some(dir) = installed_link.parent() else {
        return false;
    };
    let target = normalize_dir(dir);
    path_entries()
        .iter()
        .any(|entry| normalize_dir(entry) == target)
}

pub(super) fn detect(paths: &Paths) -> Snapshot {
    let Some(home) = env::home_dir() else {
        return Snapshot {
            bundled: paths.bundled_cli.clone(),
            ..Snapshot::default()
        };
    };
    let shim = shim_path(paths);
    let found = find_installed_link(&home);
    let installed = found
        .as_ref()
        .filter(|link| leads_to_our_shim(link, &shim))
        .cloned();
    if installed.is_some() && paths.bundled_cli.is_some() {
        let _ = ensure_shim(paths);
    }

    let first = first_on_path();
    let on_path = first
        .as_deref()
        .is_some_and(|candidate| runs_our_shim(candidate, &shim));
    let shadowed_by = first.filter(|candidate| {
        !runs_our_shim(candidate, &shim) && found.as_deref() != Some(candidate.as_path())
    });

    let path_setup = if on_path || shadowed_by.is_some() {
        None
    } else if let Some(link) = installed.as_deref()
        && !folder_on_path(link)
    {
        shell_profile(&home, link).map(|profile| PathSetup {
            added: profile_has_line(&profile),
            display_file: profile.display_file,
        })
    } else {
        None
    };

    Snapshot {
        bundled: paths.bundled_cli.clone(),
        installed_path: installed,
        on_path,
        shadowed_by,
        path_setup,
    }
}

fn replace_symlink(target: &Path, link: &Path) -> io::Result<()> {
    let dir = link.parent().unwrap_or_else(|| Path::new("."));
    let staging = dir.join(format!(".ice-link-{}.tmp", uuid::Uuid::new_v4()));
    symlink(target, &staging)?;
    if let Err(error) = fs::rename(&staging, link) {
        let _ = fs::remove_file(&staging);
        return Err(error);
    }
    Ok(())
}

pub(super) fn install(paths: &Paths) -> Result<Snapshot, String> {
    let home =
        env::home_dir().ok_or_else(|| "Could not determine your home directory.".to_owned())?;
    let shim = ensure_shim(paths)?;
    let replaced = find_installed_link(&home);
    if let Some(existing) = replaced.as_deref()
        && leads_to_our_shim(existing, &shim)
    {
        return Ok(detect(paths));
    }

    if let Some(first) = first_on_path()
        && !runs_our_shim(&first, &shim)
        && replaced.as_deref() != Some(first.as_path())
    {
        return Err(format!(
            "Another `ice` at {} runs first in a new terminal. Remove it first.",
            first.display()
        ));
    }

    let on_path: Vec<String> = path_entries().iter().map(|p| normalize_dir(p)).collect();
    let candidates = user_candidates(&home);
    let mut ordered = Vec::new();
    if let Some(dir) = replaced.as_deref().and_then(Path::parent) {
        ordered.push(dir.to_path_buf());
    }
    for candidate in &candidates {
        if on_path.contains(&normalize_dir(candidate)) && !ordered.contains(candidate) {
            ordered.push(candidate.clone());
        }
    }
    for candidate in &candidates {
        if !ordered.contains(candidate) {
            ordered.push(candidate.clone());
        }
    }

    for directory in ordered {
        if fs::create_dir_all(&directory).is_err() {
            continue;
        }
        let link = directory.join("ice");
        let linked = if replaced.as_deref() == Some(link.as_path()) {
            replace_symlink(&shim, &link).is_ok()
        } else {
            symlink(&shim, &link).is_ok()
        };
        if !linked {
            continue;
        }
        if let Some(old) = replaced.as_deref()
            && old != link
        {
            let _ = fs::remove_file(old);
        }
        return Ok(detect(paths));
    }

    Err(format!(
        "Could not link `ice` into ~/.local/bin or ~/bin (already occupied or not writable). Run {} directly.",
        shim.display()
    ))
}

pub(super) fn uninstall(paths: &Paths) -> Result<Snapshot, String> {
    if let Some(home) = env::home_dir() {
        for directory in user_candidates(&home) {
            let link = directory.join("ice");
            if is_our_link(&link) {
                fs::remove_file(&link)
                    .map_err(|error| format!("Could not remove {}: {error}", link.display()))?;
            }
        }
    }
    let shim = shim_path(paths);
    if is_managed_shim(&shim) {
        fs::remove_file(&shim)
            .map_err(|error| format!("Could not remove {}: {error}", shim.display()))?;
    }
    let copied = copied_cli_path(paths);
    if copied.is_file() {
        let _ = fs::remove_file(&copied);
    }
    Ok(detect(paths))
}

pub(super) fn add_to_path(paths: &Paths) -> Result<Snapshot, String> {
    let home =
        env::home_dir().ok_or_else(|| "Could not determine your home directory.".to_owned())?;
    let shim = shim_path(paths);
    let installed = find_installed_link(&home)
        .filter(|link| leads_to_our_shim(link, &shim))
        .ok_or_else(|| "Install the `ice` CLI first.".to_owned())?;
    let profile = shell_profile(&home, &installed)
        .ok_or_else(|| "Could not determine your shell startup file.".to_owned())?;
    if !folder_on_path(&installed) && !profile_has_line(&profile) {
        if let Some(parent) = profile.file.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("Could not prepare {}: {error}", profile.display_file))?;
        }
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&profile.file)
            .map_err(|error| format!("Could not open {}: {error}", profile.display_file))?;
        io::Write::write_all(
            &mut file,
            format!("\n# Added by Ice Code\n{}\n", profile.line).as_bytes(),
        )
        .map_err(|error| format!("Could not update {}: {error}", profile.display_file))?;
    }
    Ok(detect(paths))
}
