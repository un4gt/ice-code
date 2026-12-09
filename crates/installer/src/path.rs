use std::{
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub(crate) const DEFAULT_FOLDER_NAME: &str = "IceCode";
const VELOPACK_PACK_ID: &str = "IceCode";
const MAX_SQ_VERSION_BYTES: u64 = 64 * 1024;

static PROBE_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstallTarget {
    pub(crate) path: PathBuf,
    pub(crate) upgrading: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValidationError {
    Empty,
    NotAbsolute,
    DriveRoot,
    ProtectedDirectory,
    ExistingFile,
    NonEmptyUnrelated,
    DriveUnavailable,
    NotWritable,
}

pub(crate) fn default_install_dir(
    existing: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(existing) = existing
        .map(|path| normalize_display_path(&path))
        .filter(|path| path.is_absolute() && !is_root(path) && is_existing_install(path))
    {
        return Some(existing);
    }
    local_app_data
        .filter(|base| base.is_absolute())
        .map(|base| normalize_display_path(&base.join(DEFAULT_FOLDER_NAME)))
}

pub(crate) fn apply_browsed_folder(selected: &Path) -> PathBuf {
    let cleaned = normalize_display_path(selected);
    let already_named = cleaned
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case(DEFAULT_FOLDER_NAME) || name.eq_ignore_ascii_case("Ice Code")
        });
    if already_named || is_existing_install(&cleaned) {
        cleaned
    } else {
        cleaned.join(DEFAULT_FOLDER_NAME)
    }
}

pub(crate) fn is_existing_install(dir: &Path) -> bool {
    dir.join("current").join("ice-desktop.exe").is_file()
        || has_ice_code_sq_version(&dir.join("current").join("sq.version"))
}

fn has_ice_code_sq_version(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut contents = Vec::new();
    if file
        .take(MAX_SQ_VERSION_BYTES)
        .read_to_end(&mut contents)
        .is_err()
    {
        return false;
    }
    let text = String::from_utf8_lossy(&contents);
    let lower = text.to_ascii_lowercase();
    let Some(start) = lower.find("<id>") else {
        return false;
    };
    let rest = &text[start + "<id>".len()..];
    let Some(end) = lower[start + "<id>".len()..].find("</id>") else {
        return false;
    };
    rest[..end].trim().eq_ignore_ascii_case(VELOPACK_PACK_ID)
}

pub(crate) fn validate_install_dir(
    raw: &str,
    protected: &[PathBuf],
) -> Result<InstallTarget, ValidationError> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err(ValidationError::Empty);
    }
    let path = normalize_display_path(Path::new(trimmed));
    if !path.is_absolute() {
        return Err(ValidationError::NotAbsolute);
    }
    if is_root(&path) {
        return Err(ValidationError::DriveRoot);
    }
    if protected
        .iter()
        .any(|entry| paths_equal(&path, &normalize_display_path(entry)))
    {
        return Err(ValidationError::ProtectedDirectory);
    }

    if let Ok(meta) = fs::metadata(&path) {
        if !meta.is_dir() {
            return Err(ValidationError::ExistingFile);
        }
        let upgrading = is_existing_install(&path);
        if !upgrading && directory_has_entries(&path) {
            return Err(ValidationError::NonEmptyUnrelated);
        }
        if !check_dir_writable(&path) {
            return Err(ValidationError::NotWritable);
        }
        return Ok(InstallTarget { path, upgrading });
    }

    let Some(ancestor) = nearest_existing_ancestor(&path) else {
        return Err(ValidationError::DriveUnavailable);
    };
    if !ancestor.is_dir() {
        return Err(ValidationError::ExistingFile);
    }
    if !check_dir_writable(&ancestor) {
        return Err(ValidationError::NotWritable);
    }
    Ok(InstallTarget {
        path,
        upgrading: false,
    })
}

pub(crate) fn normalize_display_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    let trimmed = text.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return path.to_path_buf();
    }
    // Preserve drive roots such as `C:\`.
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return PathBuf::from(format!("{trimmed}\\"));
    }
    PathBuf::from(trimmed)
}

pub(crate) fn paths_equal(a: &Path, b: &Path) -> bool {
    let a_str = normalize_display_path(a).to_string_lossy().into_owned();
    let b_str = normalize_display_path(b).to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        a_str
            .replace('/', "\\")
            .eq_ignore_ascii_case(&b_str.replace('/', "\\"))
    }
    #[cfg(not(windows))]
    {
        a_str == b_str
    }
}

pub(crate) fn nearest_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut current = Some(path);
    while let Some(candidate) = current {
        if candidate.exists() {
            return Some(candidate.to_path_buf());
        }
        current = candidate.parent();
    }
    None
}

fn is_root(path: &Path) -> bool {
    path.parent().is_none()
}

fn directory_has_entries(dir: &Path) -> bool {
    match fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => true,
    }
}

fn check_dir_writable(dir: &Path) -> bool {
    let pid = std::process::id();
    for _ in 0..8 {
        let seq = PROBE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let probe = dir.join(format!(".ice-setup-write-check-{pid}-{seq}"));
        match OpenOptions::new().write(true).create_new(true).open(&probe) {
            Ok(file) => {
                drop(file);
                let _ = fs::remove_file(&probe);
                return true;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }
    false
}

#[cfg(windows)]
pub(crate) fn protected_directories() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for key in [
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "SystemRoot",
        "WINDIR",
    ] {
        if let Some(value) = std::env::var_os(key).filter(|v| !v.is_empty()) {
            dirs.push(PathBuf::from(value));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(local).join("Programs"));
    }
    if let Some(user) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        let home = PathBuf::from(user);
        dirs.push(home.join("Desktop"));
        dirs.push(home.join("Documents"));
        dirs.push(home.join("Downloads"));
    }
    dirs
}

#[cfg(windows)]
pub(crate) fn detected_existing_install() -> Option<PathBuf> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\IceCode")
        .ok()?;
    let value: String = key.get_value("InstallLocation").ok()?;
    let trimmed = value.trim().trim_matches('"');
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_appends_ice_code_subfolder_unless_already_named_or_installed() -> std::io::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let parent = dir.path().join("Apps");
        fs::create_dir_all(&parent)?;
        assert_eq!(apply_browsed_folder(&parent), parent.join("IceCode"));

        let named = parent.join("IceCode");
        assert_eq!(apply_browsed_folder(&named), named);

        let spaced = parent.join("Ice Code");
        assert_eq!(apply_browsed_folder(&spaced), spaced);

        let existing = parent.join("CustomInstall");
        fs::create_dir_all(existing.join("current"))?;
        fs::write(existing.join("current").join("ice-desktop.exe"), b"")?;
        assert_eq!(apply_browsed_folder(&existing), existing);

        let other_velopack = parent.join("OtherApp");
        fs::create_dir_all(other_velopack.join("current"))?;
        fs::write(other_velopack.join("Update.exe"), b"")?;
        fs::write(
            other_velopack.join("current").join("sq.version"),
            b"<package><metadata><id>OtherApp</id></metadata></package>",
        )?;
        assert_eq!(
            apply_browsed_folder(&other_velopack),
            other_velopack.join("IceCode")
        );
        Ok(())
    }

    #[test]
    fn default_prefers_existing_installation_over_local_app_data() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let local = dir.path().join("LocalAppData");
        let existing = dir.path().join("CustomDir");
        fs::create_dir_all(existing.join("current"))?;
        fs::write(existing.join("current").join("ice-desktop.exe"), b"")?;

        assert_eq!(
            default_install_dir(Some(existing.clone()), Some(local.clone())),
            Some(existing)
        );
        assert_eq!(
            default_install_dir(None, Some(local.clone())),
            Some(local.join("IceCode"))
        );
        Ok(())
    }

    #[test]
    fn validate_blocks_non_empty_unrelated_dir_but_allows_existing_install() -> std::io::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let unrelated = dir.path().join("MyProjects");
        fs::create_dir_all(&unrelated)?;
        fs::write(unrelated.join("notes.txt"), b"keep me")?;
        assert_eq!(
            validate_install_dir(&unrelated.to_string_lossy(), &[]),
            Err(ValidationError::NonEmptyUnrelated)
        );

        let other_app = dir.path().join("OtherVelopackApp");
        fs::create_dir_all(other_app.join("current"))?;
        fs::write(other_app.join("Update.exe"), b"")?;
        fs::write(
            other_app.join("current").join("sq.version"),
            b"<package><metadata><id>Discord</id></metadata></package>",
        )?;
        assert_eq!(
            validate_install_dir(&other_app.to_string_lossy(), &[]),
            Err(ValidationError::NonEmptyUnrelated)
        );

        let fresh = unrelated.join("IceCode");
        assert_eq!(
            validate_install_dir(&fresh.to_string_lossy(), &[]),
            Ok(InstallTarget {
                path: fresh,
                upgrading: false,
            })
        );

        let upgrade = dir.path().join("ExistingIce");
        fs::create_dir_all(upgrade.join("current"))?;
        fs::write(upgrade.join("current").join("ice-desktop.exe"), b"")?;
        assert_eq!(
            validate_install_dir(&upgrade.to_string_lossy(), &[]),
            Ok(InstallTarget {
                path: upgrade,
                upgrading: true,
            })
        );

        let upgrade_by_manifest = dir.path().join("ExistingIceManifest");
        fs::create_dir_all(upgrade_by_manifest.join("current"))?;
        fs::write(
            upgrade_by_manifest.join("current").join("sq.version"),
            b"<package><metadata><id>IceCode</id></metadata></package>",
        )?;
        assert_eq!(
            validate_install_dir(&upgrade_by_manifest.to_string_lossy(), &[]),
            Ok(InstallTarget {
                path: upgrade_by_manifest,
                upgrading: true,
            })
        );

        let protected_target = dir.path().join("ProtectedRoot");
        fs::create_dir_all(&protected_target)?;
        assert_eq!(
            validate_install_dir(
                &protected_target.to_string_lossy(),
                std::slice::from_ref(&protected_target)
            ),
            Err(ValidationError::ProtectedDirectory)
        );
        Ok(())
    }
}
