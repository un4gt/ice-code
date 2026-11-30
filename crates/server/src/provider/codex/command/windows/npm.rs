use std::{
    env,
    ffi::OsString,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use tokio::process::Command;

// Match npm's generated cmd-shim. A custom launcher may set its own environment.
const STOCK_SHIM: &str = r#"
@echo off
goto start
:find_dp0
set dp0=%~dp0
exit /b
:start
setlocal
call :find_dp0
if exist "%dp0%\node.exe" (
  set "_prog=%dp0%\node.exe"
) else (
  set "_prog=node"
  set pathext=%pathext:;.js;=;%
)
endlocal & goto #_undefined_# 2>nul || title %comspec% & "%_prog%" "%dp0%\node_modules\@openai\codex\bin\codex.js" %*
"#;
const MANAGERS: [&str; 3] = [
    "CODEX_MANAGED_BY_BUN",
    "CODEX_MANAGED_BY_PNPM",
    "CODEX_MANAGED_BY_VITE_PLUS",
];

pub(super) struct Installed {
    executable: PathBuf,
    package: PathBuf,
    helpers: Option<PathBuf>,
}

impl Installed {
    /// npm shims depend on Node in PATH even though Codex itself is native.
    pub(super) fn find(launcher: &Path) -> Option<Self> {
        let name = launcher.file_name()?.to_str()?;
        if !launcher.is_absolute() || !name.eq_ignore_ascii_case("codex.cmd") {
            return None;
        }
        let mut script = String::new();
        File::open(launcher)
            .ok()?
            .take(16 * 1024)
            .read_to_string(&mut script)
            .ok()?;
        let script = script.to_ascii_lowercase();
        if !script
            .split_ascii_whitespace()
            .eq(STOCK_SHIM.split_ascii_whitespace())
        {
            return None;
        }
        let scope = launcher.parent()?.join("node_modules").join("@openai");
        let package = scope.join("codex");
        if !package.join("bin").join("codex.js").is_file() {
            return None;
        }
        let (platform, target) = match env::consts::ARCH {
            "x86_64" => ("codex-win32-x64", "x86_64-pc-windows-msvc"),
            "aarch64" => ("codex-win32-arm64", "aarch64-pc-windows-msvc"),
            _ => return None,
        };
        for platform_dir in [
            package.join("node_modules").join("@openai").join(platform),
            scope.join(platform),
            package.clone(),
        ] {
            let vendor = platform_dir.join("vendor").join(target);
            for bin in ["bin", "codex"] {
                let executable = vendor.join(bin).join("codex.exe");
                if executable.is_file() {
                    return Some(Self {
                        executable,
                        package,
                        helpers: ["codex-path", "path"]
                            .into_iter()
                            .map(|directory| vendor.join(directory))
                            .find(|directory| directory.is_dir()),
                    });
                }
            }
        }
        None
    }

    pub(super) fn command(self, path: Option<OsString>) -> io::Result<Command> {
        let mut command = super::super::new(&self.executable);
        command.env("CODEX_MANAGED_PACKAGE_ROOT", self.package);
        for manager in MANAGERS {
            command.env_remove(manager);
        }
        command.env("CODEX_MANAGED_BY_NPM", "1");
        if let Some(helpers) = self.helpers {
            let path = path.or_else(|| env::var_os("PATH")).unwrap_or_default();
            let path = env::join_paths(std::iter::once(helpers).chain(env::split_paths(&path)))
                .map_err(io::Error::other)?;
            command.env("PATH", path);
        } else if let Some(path) = path {
            command.env("PATH", path);
        }
        Ok(command)
    }
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsStr, fs};

    use super::*;

    #[test]
    fn stock_npm_shim_uses_native_codex_without_node_in_path() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let package = directory.path().join("node_modules/@openai/codex");
        let (platform, target) = match env::consts::ARCH {
            "x86_64" => ("codex-win32-x64", "x86_64-pc-windows-msvc"),
            "aarch64" => ("codex-win32-arm64", "aarch64-pc-windows-msvc"),
            _ => return Ok(()),
        };
        let vendor = package
            .join("node_modules/@openai")
            .join(platform)
            .join("vendor")
            .join(target);
        let helpers = vendor.join("codex-path");
        let executable = vendor.join("bin/codex.exe");
        let shim = directory.path().join("codex.cmd");
        fs::create_dir_all(package.join("bin"))?;
        fs::create_dir_all(vendor.join("bin"))?;
        fs::create_dir(&helpers)?;
        fs::write(&executable, [])?;
        fs::write(package.join("bin/codex.js"), [])?;
        fs::write(&shim, STOCK_SHIM.replace('\n', "\r\n"))?;

        let install = Installed::find(&shim)
            .ok_or_else(|| io::Error::other("npm launcher did not resolve to Codex"))?;
        let path = directory.path().as_os_str().to_owned();
        let command = install.command(Some(path))?;
        let command = command.as_std();
        assert_eq!(Path::new(command.get_program()), executable);
        let environment: std::collections::BTreeMap<_, _> = command.get_envs().collect();
        assert_eq!(
            environment[OsStr::new("CODEX_MANAGED_BY_NPM")],
            Some(OsStr::new("1"))
        );
        assert_eq!(
            environment[OsStr::new("CODEX_MANAGED_PACKAGE_ROOT")].map(Path::new),
            Some(package.as_path())
        );
        let paths = environment[OsStr::new("PATH")]
            .ok_or_else(|| io::Error::other("Missing launcher PATH"))?;
        assert_eq!(
            env::split_paths(paths).collect::<Vec<_>>(),
            [helpers, directory.path().to_owned()]
        );

        fs::write(&shim, format!("set CODEX_HOME=C:\\custom\n{STOCK_SHIM}"))?;
        assert!(Installed::find(&shim).is_none());
        Ok(())
    }
}
