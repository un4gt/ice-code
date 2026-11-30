use super::*;

const POWERSHELL_ENV: &str = r#"
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$values = @{}
foreach ($name in 'PATH','FNM_DIR','FNM_MULTISHELL_PATH','CODEX_HOME','NODE_EXTRA_CA_CERTS') {
    $value = [Environment]::GetEnvironmentVariable($name)
    if ($value) { $values[$name] = $value }
}
$aliases = @{}
foreach ($name in 'codex','claude','pi','opencode') {
    $alias = Get-Alias -Name $name -ErrorAction SilentlyContinue
    if ($alias -and $alias.ResolvedCommand.CommandType -eq 'Application') {
        $aliases[$name] = $alias.ResolvedCommand.Path
    }
}
'ICE_PROVIDER_ENV=' + (@{ variables = $values; aliases = $aliases } | ConvertTo-Json -Compress)
exit 0
"#;

pub(super) fn extensions(supported: &[&str], override_value: Option<&str>) -> Vec<String> {
    let inherited = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    override_value
        .unwrap_or(&inherited)
        .split(';')
        .map(|ext| ext.trim().trim_start_matches('.'))
        .filter(|ext| {
            supported
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(ext))
        })
        .map(str::to_owned)
        .collect()
}

pub(super) fn append_install_paths(paths: &mut Vec<PathBuf>) {
    for path in super::registry::paths() {
        append_paths(paths, env::split_paths(&path));
    }
    for (base, subdir) in [
        ("APPDATA", "npm"),
        ("LOCALAPPDATA", r"Programs\nodejs"),
        ("LOCALAPPDATA", r"Volta\bin"),
        ("LOCALAPPDATA", "pnpm"),
        ("LOCALAPPDATA", r"Microsoft\WinGet\Links"),
        ("USERPROFILE", r".local\bin"),
        ("USERPROFILE", r".bun\bin"),
        ("USERPROFILE", r"scoop\shims"),
        ("ProgramFiles", "nodejs"),
        ("FNM_MULTISHELL_PATH", ""),
        ("FNM_DIR", r"aliases\default"),
        ("APPDATA", r"fnm\aliases\default"),
        ("USERPROFILE", r".fnm\aliases\default"),
        ("NVM_SYMLINK", ""),
        ("PNPM_HOME", ""),
        ("VOLTA_HOME", "bin"),
    ] {
        append_paths(
            paths,
            env::var_os(base)
                .map(|path| PathBuf::from(path).join(subdir))
                .filter(|path| path.is_dir()),
        );
    }
}

pub(super) fn shells(paths: &[PathBuf]) -> Vec<PathBuf> {
    [
        ("pwsh.exe", "ProgramFiles", r"PowerShell\7\pwsh.exe"),
        (
            "powershell.exe",
            "SystemRoot",
            r"System32\WindowsPowerShell\v1.0\powershell.exe",
        ),
        ("cmd.exe", "SystemRoot", r"System32\cmd.exe"),
    ]
    .into_iter()
    .filter_map(|(name, root, relative)| {
        env::var_os(root)
            .map(|dir| PathBuf::from(dir).join(relative))
            .filter(|system| system.is_absolute() && system.is_file())
            .or_else(|| find(paths, Path::new(name), &[]))
    })
    .collect()
}

pub(super) async fn capture(shell: &Path) -> Option<ShellEnvironment> {
    if shell.file_name()?.eq_ignore_ascii_case("cmd.exe") {
        // Let CMD execute AutoRun, then print its PATH without interpolating its contents as code.
        let bytes = capture_output(shell, &["/u", "/c", "set PATH"]).await?;
        let units: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        let output = String::from_utf16_lossy(&units);
        let path = output
            .lines()
            .rev()
            .filter_map(|line| line.split_once('='))
            .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))?
            .1;
        return Some(ShellEnvironment {
            path: path.into(),
            ..Default::default()
        });
    }
    let bytes = capture_output(
        shell,
        &["-NoLogo", "-NonInteractive", "-Command", POWERSHELL_ENV],
    )
    .await?;
    #[derive(serde::Deserialize)]
    struct Snapshot {
        variables: BTreeMap<String, String>,
        aliases: BTreeMap<String, PathBuf>,
    }
    let Snapshot {
        mut variables,
        aliases,
    } = String::from_utf8_lossy(&bytes)
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str(line.strip_prefix("ICE_PROVIDER_ENV=")?).ok())?;
    let path = variables.remove("PATH")?.into();
    if env::var_os("CODEX_HOME").is_some_and(|value| !value.is_empty()) {
        variables.remove("CODEX_HOME");
    }
    Some(ShellEnvironment {
        path,
        variables,
        aliases,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cached_cmd_paths_serve_four_drivers_and_are_discarded_on_refresh() -> io::Result<()> {
        let inherited = env::var_os("PATH").ok_or_else(|| io::Error::other("Missing PATH"))?;
        let directory = tempfile::tempdir()?;
        let cli = directory.path().join("fake.exe");
        std::fs::write(&cli, [])?;
        let cmd = shells(&env::split_paths(&inherited).collect::<Vec<_>>())
            .into_iter()
            .find(|path| {
                path.file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
            })
            .ok_or_else(|| io::Error::other("Missing CMD"))?;
        // A private copy gives this test its own shell cache key. CMD's real /U output
        // also exercises paths that cannot be represented in the OEM code page.
        let private_cmd = directory.path().join("cmd.exe");
        std::fs::copy(cmd, &private_cmd)?;
        let environment = capture(&private_cmd)
            .await
            .ok_or_else(|| io::Error::other("Could not read initialized CMD PATH"))?;
        assert!(!environment.path.is_empty());
        let snapshots = Mutex::new(BTreeMap::new());
        let mut cache = snapshots.lock().await;
        cache.insert(
            private_cmd.clone(),
            Some(ShellEnvironment {
                path: directory.path().into(),
                ..Default::default()
            }),
        );
        drop(cache);
        for driver in ["codex", "pi", "opencode", "claude"] {
            let name = format!("{driver}-test.exe");
            std::fs::copy(&cli, directory.path().join(&name))?;
            let located = resolve_from_shells(
                Path::new(&name),
                &[],
                &["exe"],
                vec![private_cmd.clone()],
                &snapshots,
            )
            .await?;
            assert_eq!(located.program, directory.path().join(name));
        }
        snapshots.lock().await.clear();
        assert!(
            resolve_from_shells(
                Path::new("pi-test.exe"),
                &[],
                &["exe"],
                vec![private_cmd],
                &snapshots
            )
            .await
            .is_err()
        );
        Ok(())
    }
}
