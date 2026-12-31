use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

// Existing releases use this exact marker to recognize and remove our launchers.
const MARKER: &str = "Written by Ice Code: runs the desktop app's bundled ice CLI.";
const MAX_SHIM_BYTES: u64 = 16 * 1024;
const MOVED_MESSAGE: &str =
    "ICE Code Desktop has moved or been removed. Open the app once to update this command.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathSetup {
    pub display_file: String,
    pub added: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub bundled: Option<PathBuf>,
    pub installed_path: Option<PathBuf>,
    pub on_path: bool,
    pub shadowed_by: Option<PathBuf>,
    pub path_setup: Option<PathSetup>,
}

#[derive(Clone, Debug)]
pub struct Paths {
    pub base_dir: PathBuf,
    #[cfg(windows)]
    pub userdata: PathBuf,
    pub bin_dir: PathBuf,
    pub desktop_exe: Option<PathBuf>,
    pub bundled_cli: Option<PathBuf>,
}

impl Paths {
    pub fn from_userdata(userdata: &Path) -> Self {
        let base_dir = userdata.parent().unwrap_or(userdata).to_path_buf();
        let desktop_exe = env::current_exe().ok();
        let bundled_cli = desktop_exe.as_deref().and_then(find_bundled_cli);
        Self {
            bin_dir: base_dir.join("bin"),
            base_dir,
            #[cfg(windows)]
            userdata: userdata.to_path_buf(),
            desktop_exe,
            bundled_cli,
        }
    }
}

fn find_bundled_cli(desktop_exe: &Path) -> Option<PathBuf> {
    let dir = desktop_exe.parent()?;
    let candidate = dir.join(format!("ice{}", env::consts::EXE_SUFFIX));
    candidate.is_file().then_some(candidate)
}

fn is_managed_shim(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() > MAX_SHIM_BYTES {
        return false;
    }
    fs::read_to_string(path).is_ok_and(|content| content.contains(MARKER))
}

pub fn detect(paths: &Paths) -> Snapshot {
    #[cfg(windows)]
    {
        windows::detect(paths)
    }
    #[cfg(not(windows))]
    {
        unix::detect(paths)
    }
}

pub fn install(paths: &Paths) -> Result<Snapshot, String> {
    #[cfg(windows)]
    {
        windows::install(paths)
    }
    #[cfg(not(windows))]
    {
        unix::install(paths)
    }
}

pub fn uninstall(paths: &Paths) -> Result<Snapshot, String> {
    #[cfg(windows)]
    {
        windows::uninstall(paths)
    }
    #[cfg(not(windows))]
    {
        unix::uninstall(paths)
    }
}

#[cfg(target_os = "windows")]
pub fn uninstall_for_userdata(userdata: &Path) {
    let paths = Paths::from_userdata(userdata);
    let _ = uninstall(&paths);
}

pub fn add_to_path(paths: &Paths) -> Result<Snapshot, String> {
    #[cfg(windows)]
    {
        let _ = paths;
        Err("PATH updates are handled directly during installation on Windows.".into())
    }
    #[cfg(not(windows))]
    {
        unix::add_to_path(paths)
    }
}

fn write_file_atomic(target: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::Builder::new()
        .prefix(".ice-cli-")
        .tempfile_in(dir)?;
    io::Write::write_all(temp.as_file_mut(), content)?;
    temp.as_file().sync_all()?;
    temp.persist(target).map_err(|error| error.error)?;
    Ok(())
}
