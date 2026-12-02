use std::{env, io, process::Command};

/// Run the updater installed beside the executable by cargo-dist.
pub fn run(package: &str, version: &str) -> io::Result<()> {
    let helper =
        env::current_exe()?.with_file_name(format!("{package}-update{}", env::consts::EXE_SUFFIX));
    if !helper.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "Missing {}. Install this program with the shell or PowerShell installer from its release.",
                helper.display()
            ),
        ));
    }
    let mut command = Command::new(helper);
    if version.contains("-nightly.") {
        command.arg("--prerelease");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(command.exec())
    }
    #[cfg(not(unix))]
    {
        // Windows must release the running executable before it can be replaced.
        command.spawn().map(|_| ())
    }
}
