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

pub(super) async fn read_shell_variables(names: &[String]) -> Option<BTreeMap<String, String>> {
    let shell = shells().into_iter().next()?;
    let home = env::home_dir()?;
    capture_variables(&shell, &home, names).await
}

async fn capture_variables(
    shell: &Path,
    home: &Path,
    names: &[String],
) -> Option<BTreeMap<String, String>> {
    // The login shell loads the user's profile. A clean POSIX shell then sees
    // only exported values. Names are validated before building this command.
    let mut script =
        String::from(r#"exec /bin/sh -c 'printf "\000ICE_SHELL_ENV\000"; printf "%s\000""#);
    for name in names {
        script.push_str(&format!(" \"${{{name}-}}\""));
    }
    script.push('\'');
    let mut command = Command::new(shell);
    command.current_dir(home).args(["-ilc", &script]);
    // An interactive shell in a background process group can stop on SIGTTIN
    // even with stdin redirected. A new session owns its group and has no tty.
    // SAFETY: setsid is async-signal-safe and the child performs no allocation.
    unsafe {
        command.pre_exec(|| {
            rustix::process::setsid()
                .map(|_| ())
                .map_err(io::Error::from)
        });
    }
    let output = capture_command(&mut command).await?;
    // Ignore profile banners. NUL delimiters preserve whitespace and newlines.
    let mut fields = output.split(|byte| *byte == 0);
    fields.find(|field| *field == b"ICE_SHELL_ENV")?;
    let mut values = BTreeMap::new();
    for name in names {
        values.insert(
            name.clone(),
            std::str::from_utf8(fields.next()?).ok()?.to_owned(),
        );
    }
    Some(values)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[tokio::test]
    async fn shell_capture_only_passes_requested_exports_and_ignores_banners() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        let shell = home.path().join("test-shell");
        fs::write(
            &shell,
            r#"#!/bin/sh
[ "$1" = "-ilc" ] && [ -f ./test-shell ] || exit 1
echo "profile banner"
export CUSTOM_KEY='two lines
with spaces '
export OTHER_KEY=unrelated
LOCAL_ONLY=hidden
exec /bin/sh -c "$2"
"#,
        )?;
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o700))?;
        let names = ["CUSTOM_KEY".into(), "LOCAL_ONLY".into()];
        let values = capture_variables(&shell, home.path(), &names)
            .await
            .ok_or_else(|| io::Error::other("shell capture failed"))?;
        assert_eq!(values["CUSTOM_KEY"], "two lines\nwith spaces ");
        assert_eq!(values["LOCAL_ONLY"], "");
        assert!(!values.contains_key("OTHER_KEY"));
        Ok(())
    }
}
