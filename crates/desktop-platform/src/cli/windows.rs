use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    },
};
use winreg::{
    RegKey, RegValue,
    enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, RegType},
};

use super::{MARKER, MOVED_MESSAGE, Paths, Snapshot, is_managed_shim, write_file_atomic};

const OWNED_PATH_MARKER: &str = "cli-command-path-entry";

fn shim_path(paths: &Paths) -> PathBuf {
    paths.bin_dir.join("ice.cmd")
}

fn marker_path(paths: &Paths) -> PathBuf {
    paths.userdata.join(OWNED_PATH_MARKER)
}

fn same_windows_path(left: &str, right: &str) -> bool {
    left.trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(right.trim_end_matches(['\\', '/']))
}

fn split_path_entries(value: &str) -> Vec<String> {
    value
        .split(';')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn decode_reg_string(value: &RegValue) -> io::Result<String> {
    match value.vtype {
        RegType::REG_SZ | RegType::REG_EXPAND_SZ => {
            let units: Vec<u16> = value
                .bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect();
            let end = units
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(units.len());
            String::from_utf16(&units[..end])
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported Windows PATH registry value type",
        )),
    }
}

fn encode_reg_string(value: &str) -> Vec<u8> {
    value
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn read_user_path() -> io::Result<(String, RegType)> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let env_key = match hkcu.open_subkey_with_flags("Environment", KEY_READ) {
        Ok(key) => key,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((String::new(), RegType::REG_EXPAND_SZ));
        }
        Err(error) => return Err(error),
    };
    match env_key.get_raw_value("Path") {
        Ok(raw) => {
            let vtype = raw.vtype.clone();
            Ok((decode_reg_string(&raw)?, vtype))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok((String::new(), RegType::REG_EXPAND_SZ))
        }
        Err(error) => Err(error),
    }
}

fn write_user_path(value: &str, vtype: RegType) -> io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (env_key, _) = hkcu.create_subkey_with_flags("Environment", KEY_WRITE)?;
    let raw = RegValue {
        bytes: encode_reg_string(value).into(),
        vtype,
    };
    env_key.set_raw_value("Path", &raw)?;
    broadcast_environment_change();
    Ok(())
}

fn broadcast_environment_change() {
    let wide: Vec<u16> = "Environment\0".encode_utf16().collect();
    let mut result = 0usize;
    // SAFETY: `wide` stays alive and NUL-terminated for the duration of the synchronous call.
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(wide.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            5_000,
            Some(&mut result),
        );
    }
}

fn cmd_escape(value: &str) -> String {
    value.replace('%', "%%")
}

fn cmd_quote(value: &str) -> String {
    format!("\"{}\"", cmd_escape(value))
}

fn render_cmd_shim(
    bundled_cli: &Path,
    shim: &Path,
    base_dir: &Path,
    desktop_exe: Option<&Path>,
) -> String {
    let bundled = bundled_cli.to_string_lossy();
    let shim_str = shim.to_string_lossy();
    let home_str = base_dir.to_string_lossy();
    let desktop_str = desktop_exe.map(|path| path.to_string_lossy());
    let needs_utf8 = [&*bundled, &*shim_str, &*home_str]
        .into_iter()
        .chain(desktop_str.as_deref())
        .any(|value| !value.is_ascii());

    let mut lines = vec![
        "@echo off".to_owned(),
        format!("rem {MARKER}"),
        "setlocal EnableExtensions DisableDelayedExpansion".to_owned(),
    ];
    if needs_utf8 {
        lines.push(
            "for /f \"tokens=2 delims=:.\" %%c in ('chcp') do set \"ice_codepage=%%c\"".to_owned(),
        );
        lines.push("chcp 65001 >nul".to_owned());
    }
    lines.push(format!("set \"ICE_CLI_PATH={}\"", cmd_escape(&shim_str)));
    lines.push(format!(
        "if not defined ICE_HOME set \"ICE_HOME={}\"",
        cmd_escape(&home_str)
    ));
    if let Some(desktop) = desktop_str.as_deref() {
        lines.push(format!(
            "if not defined ICE_DESKTOP_EXE set \"ICE_DESKTOP_EXE={}\"",
            cmd_escape(desktop)
        ));
    }
    lines.push(format!("if exist {} goto run", cmd_quote(&bundled)));
    if needs_utf8 {
        lines.push("chcp %ice_codepage% >nul".to_owned());
    }
    lines.push(format!("echo {MOVED_MESSAGE} 1>&2"));
    lines.push("exit /b 127".to_owned());
    lines.push(":run".to_owned());
    lines.push(format!("{} %*", cmd_quote(&bundled)));
    lines.push("set \"ice_exit=%ERRORLEVEL%\"".to_owned());
    if needs_utf8 {
        lines.push("chcp %ice_codepage% >nul".to_owned());
    }
    lines.push("exit /b %ice_exit%".to_owned());
    lines.push(String::new());
    lines.join("\r\n")
}

fn ensure_shim(paths: &Paths) -> Result<PathBuf, String> {
    let Some(bundled_cli) = paths.bundled_cli.as_deref() else {
        return Err("No bundled `ice.exe` was found beside Ice Code Desktop.".into());
    };
    let shim = shim_path(paths);
    let content = render_cmd_shim(
        bundled_cli,
        &shim,
        &paths.base_dir,
        paths.desktop_exe.as_deref(),
    );
    if fs::read_to_string(&shim).ok().as_deref() != Some(content.as_str()) {
        write_file_atomic(&shim, content.as_bytes())
            .map_err(|error| format!("Could not write {}: {error}", shim.display()))?;
    }
    Ok(shim)
}

fn find_shadowing_cli(bin_dir: &str, user_path: &str) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(live_path) = env::var_os("PATH") {
        dirs.extend(split_path_entries(&live_path.to_string_lossy()));
    }
    for entry in split_path_entries(user_path) {
        if !dirs
            .iter()
            .any(|existing| same_windows_path(existing, &entry))
        {
            dirs.push(entry);
        }
    }

    for dir in dirs {
        if same_windows_path(&dir, bin_dir) {
            return None;
        }
        if dir.contains('%') {
            continue;
        }
        let dir_path = Path::new(&dir);
        for name in ["ice.exe", "ice.cmd", "ice.bat", "ice.com"] {
            let candidate = dir_path.join(name);
            if candidate.is_file() && !is_managed_shim(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

pub(super) fn detect(paths: &Paths) -> Snapshot {
    let bin_dir = paths.bin_dir.to_string_lossy().into_owned();
    let shim = shim_path(paths);
    let user_path = read_user_path().map(|(value, _)| value).unwrap_or_default();
    let entries = split_path_entries(&user_path);
    let on_user_path = entries
        .iter()
        .any(|entry| same_windows_path(entry, &bin_dir));
    let shim_managed = is_managed_shim(&shim);
    let owned = marker_path(paths).is_file();

    let installed = if (owned || shim_managed) && on_user_path && shim_managed {
        if paths.bundled_cli.is_some() {
            let _ = ensure_shim(paths);
        }
        Some(shim)
    } else {
        None
    };

    let shadowed_by = find_shadowing_cli(&bin_dir, &user_path);
    let on_path = installed.is_some() && shadowed_by.is_none();

    Snapshot {
        bundled: paths.bundled_cli.clone(),
        installed_path: installed,
        on_path,
        shadowed_by,
        path_setup: None,
    }
}

pub(super) fn install(paths: &Paths) -> Result<Snapshot, String> {
    let bin_dir = paths.bin_dir.to_string_lossy().into_owned();
    if bin_dir.contains(';') {
        return Err(format!(
            "Cannot add {bin_dir} to PATH because it contains `;`."
        ));
    }
    let _ = ensure_shim(paths)?;
    let (user_path, vtype) =
        read_user_path().map_err(|error| format!("Could not read your Windows PATH: {error}"))?;
    let mut entries = split_path_entries(&user_path);
    if !entries
        .iter()
        .any(|entry| same_windows_path(entry, &bin_dir))
    {
        entries.push(bin_dir.clone());
        write_user_path(&entries.join(";"), vtype)
            .map_err(|error| format!("Could not update your Windows PATH: {error}"))?;
    }
    write_file_atomic(&marker_path(paths), format!("{bin_dir}\n").as_bytes())
        .map_err(|error| format!("Added `ice` to PATH, but could not save state: {error}"))?;
    Ok(detect(paths))
}

pub(super) fn uninstall(paths: &Paths) -> Result<Snapshot, String> {
    let bin_dir = paths.bin_dir.to_string_lossy().into_owned();
    let marker = marker_path(paths);
    let shim = shim_path(paths);

    if marker.is_file() || is_managed_shim(&shim) {
        let (user_path, vtype) = read_user_path()
            .map_err(|error| format!("Could not read your Windows PATH: {error}"))?;
        let entries = split_path_entries(&user_path);
        let kept: Vec<_> = entries
            .iter()
            .filter(|entry| !same_windows_path(entry, &bin_dir))
            .cloned()
            .collect();
        if kept.len() != entries.len() {
            write_user_path(&kept.join(";"), vtype)
                .map_err(|error| format!("Could not update your Windows PATH: {error}"))?;
        }
    }
    if marker.is_file() {
        let _ = fs::remove_file(&marker);
    }
    if is_managed_shim(&shim) {
        fs::remove_file(&shim)
            .map_err(|error| format!("Could not remove {}: {error}", shim.display()))?;
    }
    Ok(detect(paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_windows_cmd_shim_escaping_percent_and_non_ascii_paths() {
        let shim = render_cmd_shim(
            Path::new(r"C:\Users\测试%user\AppData\Local\IceCode\current\ice.exe"),
            Path::new(r"C:\Users\测试%user\.ice\bin\ice.cmd"),
            Path::new(r"C:\Users\测试%user\.ice"),
            Some(Path::new(
                r"C:\Users\测试%user\AppData\Local\IceCode\current\ice-desktop.exe",
            )),
        );
        assert!(shim.contains(MARKER));
        assert!(shim.contains("chcp 65001 >nul"));
        assert!(shim.contains("测试%%user"));
        assert!(shim.contains("ICE_DESKTOP_EXE"));
        assert!(shim.contains("goto run"));
    }

    #[test]
    fn round_trips_windows_reg_string_encoding() -> io::Result<()> {
        let original = r"%USERPROFILE%\.cargo\bin;C:\Tools\Ice";
        let value = RegValue {
            bytes: encode_reg_string(original).into(),
            vtype: RegType::REG_EXPAND_SZ,
        };
        assert_eq!(decode_reg_string(&value)?, original);
        Ok(())
    }
}
