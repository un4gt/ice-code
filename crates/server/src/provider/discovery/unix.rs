use std::os::unix::ffi::OsStringExt;

use super::*;

pub(super) fn append_install_paths(paths: &mut Vec<PathBuf>) {
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        append_paths(
            paths,
            [
                ".local/bin",
                ".volta/bin",
                ".bun/bin",
                ".local/share/pnpm",
                ".opencode/bin",
                "Library/pnpm",
                ".fnm/aliases/default/bin",
                ".local/share/fnm/aliases/default/bin",
                "Library/Application Support/fnm/aliases/default/bin",
            ]
            .map(|dir| home.join(dir))
            .into_iter()
            .filter(|dir| dir.is_dir()),
        );
        if let Ok(entries) = std::fs::read_dir(home.join(".nvm/versions/node")) {
            let mut bins: Vec<_> = entries
                .flatten()
                .map(|entry| entry.path().join("bin"))
                .filter(|dir| dir.is_dir())
                .collect();
            bins.sort_by(|a, b| b.cmp(a));
            append_paths(paths, bins);
        }
    }
    for (key, relative) in [
        ("VOLTA_HOME", "bin"),
        ("PNPM_HOME", ""),
        ("NVM_BIN", ""),
        ("FNM_DIR", "aliases/default/bin"),
    ] {
        append_paths(
            paths,
            env::var_os(key)
                .map(|path| PathBuf::from(path).join(relative))
                .filter(|path| path.is_dir()),
        );
    }
}

pub(super) fn shells() -> Vec<PathBuf> {
    env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file())
        .into_iter()
        .collect()
}

pub(super) async fn capture(shell: &Path) -> Option<ShellEnvironment> {
    let bytes = capture_output(
        shell,
        &["-lc", r#"printf '\nICE_PROVIDER_PATH=%s\n' "$PATH""#],
    )
    .await?;
    let path = bytes
        .split(|b| *b == b'\n')
        .rev()
        .find_map(|line| line.strip_prefix(b"ICE_PROVIDER_PATH="))?;
    Some(ShellEnvironment {
        path: OsString::from_vec(path.to_vec()),
        ..Default::default()
    })
}
