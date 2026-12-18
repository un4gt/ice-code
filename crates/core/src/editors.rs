use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct Editor {
    pub id: &'static str,
    pub label: &'static str,
    program: PathBuf,
    arguments: &'static [&'static str],
}

struct Definition {
    id: &'static str,
    label: &'static str,
    cli: &'static [&'static str],
    windows: Installation,
    arguments: &'static [&'static str],
}

enum Installation {
    Program {
        directory: &'static str,
        executable: &'static str,
    },
    JetBrains,
}

impl Definition {
    const fn program(
        id: &'static str,
        label: &'static str,
        cli: &'static [&'static str],
        directory: &'static str,
        executable: &'static str,
        arguments: &'static [&'static str],
    ) -> Self {
        Self {
            id,
            label,
            cli,
            windows: Installation::Program {
                directory,
                executable,
            },
            arguments,
        }
    }

    const fn jetbrains(
        id: &'static str,
        label: &'static str,
        cli: &'static [&'static str],
    ) -> Self {
        Self {
            id,
            label,
            cli,
            windows: Installation::JetBrains,
            arguments: &[],
        }
    }
}

// On Windows, MSYS2 can provide a separate Zed installation as zeditor.exe.
const ZED_CLI: &[&str] = if cfg!(windows) {
    &["zed", "zeditor"]
} else {
    &["zeditor", "zed"]
};

const EDITORS: &[Definition] = &[
    Definition::program(
        "vscode",
        "VS Code",
        &["code"],
        "Microsoft VS Code",
        "Code.exe",
        &["--reuse-window"],
    ),
    Definition::program(
        "vscode-insiders",
        "VS Code Insiders",
        &["code-insiders"],
        "Microsoft VS Code Insiders",
        "Code - Insiders.exe",
        &["--reuse-window"],
    ),
    Definition::program(
        "cursor",
        "Cursor",
        &["cursor"],
        "Cursor",
        "Cursor.exe",
        &["--classic"],
    ),
    Definition::program(
        "vscodium",
        "VSCodium",
        &["codium"],
        "VSCodium",
        "VSCodium.exe",
        &["--reuse-window"],
    ),
    Definition::program("zed", "Zed", ZED_CLI, "Zed", "zed.exe", &[]),
    Definition::program(
        "antigravity",
        "Antigravity",
        &["antigravity-ide", "agy-ide"],
        "Antigravity IDE",
        "Antigravity IDE.exe",
        &[],
    ),
    Definition::program("trae", "Trae", &["trae"], "Trae", "Trae.exe", &[]),
    Definition::program("kiro", "Kiro", &["kiro"], "Kiro", "Kiro.exe", &[]),
    Definition::jetbrains("idea", "IntelliJ IDEA", &["idea"]),
    Definition::jetbrains("aqua", "Aqua", &["aqua"]),
    Definition::jetbrains("clion", "CLion", &["clion"]),
    Definition::jetbrains("datagrip", "DataGrip", &["datagrip"]),
    Definition::jetbrains("dataspell", "DataSpell", &["dataspell"]),
    Definition::jetbrains("goland", "GoLand", &["goland"]),
    Definition::jetbrains("phpstorm", "PhpStorm", &["phpstorm"]),
    Definition::jetbrains("pycharm", "PyCharm", &["pycharm"]),
    Definition::jetbrains("rider", "Rider", &["rider"]),
    Definition::jetbrains("rubymine", "RubyMine", &["rubymine"]),
    Definition::jetbrains("rustrover", "RustRover", &["rustrover"]),
    Definition::jetbrains("webstorm", "WebStorm", &["webstorm"]),
];

pub fn installed_editors() -> Vec<Editor> {
    let mut directories: Vec<_> = env::var_os("PATH")
        .map(|path| {
            env::split_paths(&path)
                .filter(|path| path.is_absolute())
                .collect()
        })
        .unwrap_or_default();
    let home = env::var_os("HOME").map(PathBuf::from);
    let local = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let roots: Vec<_> = local
        .iter()
        .map(|path| path.join("Programs"))
        .chain(
            ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
                .into_iter()
                .filter_map(env::var_os)
                .map(PathBuf::from),
        )
        .collect();
    if cfg!(windows) {
        if let Some(local) = &local {
            directories.push(local.join("JetBrains/Toolbox/scripts"));
            directories.push(local.join("Microsoft/WindowsApps"));
        }
    } else {
        directories.extend(home.iter().map(|home| home.join(".local/bin")));
        directories.extend(["/usr/local/bin", "/usr/bin", "/snap/bin"].map(PathBuf::from));
        let data = env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| home.map(|home| home.join(".local/share")));
        directories.extend(data.map(|path| path.join("JetBrains/Toolbox/scripts")));
    }

    EDITORS
        .iter()
        .filter_map(|definition| {
            let application = if cfg!(windows) {
                windows_application(definition, &roots)
            } else {
                None
            };
            let program = application.or_else(|| find_command(definition, &directories))?;
            let arguments = if definition.id == "kiro" && cfg!(target_os = "linux") {
                &["ide"][..]
            } else {
                definition.arguments
            };
            Some(Editor {
                id: definition.id,
                label: definition.label,
                program,
                arguments,
            })
        })
        .collect()
}

fn find_command(definition: &Definition, directories: &[PathBuf]) -> Option<PathBuf> {
    for name in definition.cli {
        for directory in directories {
            if cfg!(windows) {
                let variants = [
                    format!("{name}.exe"),
                    format!("{name}64.exe"),
                    format!("{name}.cmd"),
                    format!("{name}.bat"),
                ];
                if let Some(program) = variants
                    .iter()
                    .map(|file| directory.join(file))
                    .find(|file| executable(file))
                {
                    return Some(program);
                }
            } else {
                // ZFS installs a different `zed` command in system paths.
                if *name == "zed" && !directory.ends_with(".local/bin") {
                    continue;
                }
                let program = directory.join(name);
                if executable(&program) {
                    return Some(program);
                }
            }
        }
    }
    None
}

fn windows_application(definition: &Definition, roots: &[PathBuf]) -> Option<PathBuf> {
    match definition.windows {
        Installation::Program {
            directory,
            executable: program,
        } => roots.iter().find_map(|root| {
            let directory = root.join(directory);
            [directory.join(program), directory.join("bin").join(program)]
                .into_iter()
                .find(|path| executable(path))
                .or_else(|| {
                    find_command(
                        definition,
                        &[directory.join("bin"), directory.join("resources/app/bin")],
                    )
                })
        }),
        Installation::JetBrains => roots.iter().find_map(|root| {
            let root = root.join("JetBrains");
            fs::read_dir(root).ok()?.flatten().find_map(|entry| {
                let name = entry.file_name();
                name.to_string_lossy()
                    .starts_with(definition.label)
                    .then(|| find_command(definition, &[entry.path().join("bin")]))
                    .flatten()
            })
        }),
    }
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    metadata.is_file()
}

impl Editor {
    pub fn open(&self, path: &Path) -> io::Result<()> {
        self.open_at(path, "")
    }

    /// A source location is formatted as ":line" or ":line:column".
    pub fn open_at(&self, path: &Path, position: &str) -> io::Result<()> {
        let mut command = Command::new(&self.program);
        command.args(self.arguments);
        if !position.is_empty()
            && matches!(
                self.id,
                "vscode"
                    | "vscode-insiders"
                    | "cursor"
                    | "vscodium"
                    | "trae"
                    | "kiro"
                    | "antigravity"
                    | "zed"
            )
        {
            if self.id != "zed" {
                command.arg("--goto");
            }
            let mut location = path.as_os_str().to_owned();
            location.push(position);
            command.arg(location);
        } else {
            if let Some(line) = position.strip_prefix(':').and_then(|s| s.split(':').next()) {
                command.args(["--line", line]);
            }
            command.arg(path);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let label = self.label;
        let (result, reply) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("ice-editor".into())
            .spawn(move || {
                let mut child = match command.spawn() {
                    Ok(child) => child,
                    Err(error) => {
                        let _ = result.send(Err(error));
                        return;
                    }
                };
                let until = Instant::now() + Duration::from_millis(150);
                loop {
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            let launch = if status.success() {
                                Ok(())
                            } else {
                                Err(io::Error::other(format!("{label} exited with {status}")))
                            };
                            let _ = result.send(launch);
                            return;
                        }
                        Ok(None) if Instant::now() < until => {
                            thread::sleep(Duration::from_millis(15))
                        }
                        status => {
                            let _ = result.send(status.map(|_| ()));
                            let _ = child.wait();
                            return;
                        }
                    }
                }
            })?;
        reply.recv().map_err(io::Error::other)?
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn zed_prefers_windows_cli_even_when_zeditor_is_first_on_path() -> io::Result<()> {
        let zed = EDITORS
            .iter()
            .find(|editor| editor.id == "zed")
            .ok_or_else(|| io::Error::other("missing Zed definition"))?;
        let msys = tempfile::tempdir()?;
        let native = tempfile::tempdir()?;
        let directories = [msys.path().to_owned(), native.path().to_owned()];
        let fallback = msys.path().join("zeditor.exe");
        let preferred = native.path().join("zed.exe");

        fs::write(&fallback, [])?;
        assert_eq!(find_command(zed, &directories), Some(fallback));
        fs::write(&preferred, [])?;
        assert_eq!(find_command(zed, &directories), Some(preferred));
        Ok(())
    }
}
