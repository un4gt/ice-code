use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::{ChildStdin, Command, Stdio},
    sync::{Mutex, mpsc},
    time::Duration,
};

use sha2::{Digest, Sha256};
use tempfile::{Builder, TempPath};

use super::{Download, error};

// The waiter owns the read end. The OS closes this last writer at process exit,
// after the application has had the opportunity to shut down its local session.
static WAITER: Mutex<Option<ChildStdin>> = Mutex::new(None);

pub(in crate::app) fn startup_error() -> Option<String> {
    (std::env::var_os("ICE_DESKTOP_UPDATE_RECOVERY").as_deref() == Some("restored".as_ref()))
        .then(|| "The Desktop update could not be installed or launched. Your previous version was reopened.".to_owned())
}

fn stage(download: &Download, target: &Path) -> io::Result<TempPath> {
    let directory = target
        .parent()
        .ok_or_else(|| io::Error::other("Missing installation directory"))?;
    let mut input = File::open(download.file.as_ref())?;
    if input.metadata()?.len() != download.bytes {
        return Err(io::Error::other("Downloaded archive length changed"));
    }
    let mut hash = Sha256::new();
    io::copy(&mut input, &mut hash)?;
    if <[u8; 32]>::from(hash.finalize()) != download.sha256 {
        return Err(io::Error::other(
            "Downloaded archive failed SHA-256 verification before install",
        ));
    }
    use std::io::Seek;
    input.rewind()?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(input));
    let mut staged = Builder::new()
        .prefix(".ice-desktop-update-")
        .tempfile_in(directory)?;
    let version = semver::Version::parse(&download.version).map_err(io::Error::other)?;
    let resources = directory.join("ice-resources").join(version.to_string());
    std::fs::create_dir_all(&resources)?;
    let mut library = Builder::new().tempfile_in(&resources)?;
    let library_name = libloading::library_filename("ice_grammars");
    let exe_name = format!("ice-desktop{}", std::env::consts::EXE_SUFFIX);
    let (mut found_exe, mut found_library) = (false, false);
    for entry in archive.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file()
            || entry.size() == 0
            || entry.size() > super::MAX_EXECUTABLE_SIZE
        {
            return Err(io::Error::other("Invalid Desktop update archive entry"));
        }
        let path = entry.path()?;
        let output = if path.as_ref() == Path::new(&exe_name) && !found_exe {
            found_exe = true;
            staged.as_file_mut()
        } else if path.as_ref() == Path::new(&library_name) && !found_library {
            found_library = true;
            library.as_file_mut()
        } else {
            return Err(io::Error::other("Unexpected Desktop update archive entry"));
        };
        if io::copy(&mut entry, output)? != entry.size() {
            return Err(io::Error::other("Incomplete Desktop update archive entry"));
        }
    }
    if !found_exe || !found_library {
        return Err(io::Error::other(
            "Desktop update is missing its executable or grammar library",
        ));
    }
    // The old executable continues using its own resources if restart or replacement fails.
    library.as_file().sync_all()?;
    library
        .persist(resources.join(library_name))
        .map_err(|e| e.error)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = target.metadata()?.permissions().mode() & 0o777;
        staged
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    staged.as_file().sync_all()?;
    Ok(staged.into_temp_path())
}

pub(in crate::app) fn install(download: &Download) -> Result<(), String> {
    let mut waiter = WAITER.lock().map_err(error)?;
    if waiter.is_some() {
        return Err("A Desktop restart is already scheduled.".into());
    }
    let target = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(error)?;
    let staged = stage(download, &target).map_err(error)?;
    let mut command = waiter_command()?;
    command.env_remove("ICE_DESKTOP_UPDATE_RECOVERY");
    command.env("ICE_DESKTOP_UPDATE_TARGET", &target);
    command.env("ICE_DESKTOP_UPDATE_STAGE", staged.as_os_str());
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(error)?;
    // Only arm a waiter that has initialized its runtime and is listening. A cancelled
    // or timed-out setup drops the temporary file while the old application is still open.
    let armed = (|| -> io::Result<ChildStdin> {
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("Update waiter stdout unavailable"))?;
        let (sent, received) = mpsc::channel();
        std::thread::Builder::new()
            .name("desktop-update-handshake".into())
            .spawn(move || {
                let mut line = String::new();
                let _ = sent.send(
                    BufReader::new(stdout)
                        .take(64)
                        .read_line(&mut line)
                        .map(|_| line),
                );
            })?;
        let greeting = received
            .recv_timeout(Duration::from_secs(15))
            .map_err(io::Error::other)??;
        if greeting.trim_end() != "READY" {
            return Err(io::Error::other("Desktop update waiter failed to start"));
        }
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("Update waiter stdin unavailable"))?;
        // Transfer ownership only once the helper is ready. It removes the sibling file
        // after use; the downloaded original remains available if setup has to be retried.
        let path = staged.keep().map_err(|e| e.error)?;
        if let Err(error) = stdin.write_all(b"install\n") {
            let _ = std::fs::remove_file(path);
            return Err(error);
        }
        Ok(stdin)
    })();
    match armed {
        Ok(stdin) => {
            *waiter = Some(stdin);
            Ok(())
        }
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(error.to_string())
        }
    }
}

#[cfg(windows)]
fn waiter_command() -> Result<Command, String> {
    use std::os::windows::process::CommandExt;
    let windows = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("Windows system directory is unavailable")?;
    let mut command = Command::new(windows.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        include_str!("install.ps1"),
    ]);
    command.env(
        "ICE_DESKTOP_UPDATE_ARGS",
        windows_arguments(std::env::args_os().skip(1)),
    );
    Ok(command)
}

// .NET Framework's ProcessStartInfo accepts a single Win32 command-line string.
// Quote UTF-16 directly to preserve spaces, quotes, trailing slashes and non-UTF-8 names.
#[cfg(windows)]
fn windows_arguments(args: impl Iterator<Item = std::ffi::OsString>) -> std::ffi::OsString {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let mut result = Vec::new();
    for arg in args {
        if !result.is_empty() {
            result.push(b' ' as u16)
        }
        result.push(b'"' as u16);
        let mut slashes = 0;
        for c in arg.encode_wide() {
            if c == b'\\' as u16 {
                slashes += 1;
                continue;
            }
            let quoted = c == b'"' as u16;
            let count = if quoted { 2 * slashes + 1 } else { slashes };
            result.extend(std::iter::repeat_n(b'\\' as u16, count));
            slashes = 0;
            result.push(c);
        }
        result.extend(std::iter::repeat_n(b'\\' as u16, 2 * slashes));
        result.push(b'"' as u16);
    }
    std::ffi::OsString::from_wide(&result)
}

#[cfg(target_os = "linux")]
fn waiter_command() -> Result<Command, String> {
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        &include_str!("install.sh").replace("\r\n", "\n"),
        "ice-desktop-updater",
    ]);
    command.args(std::env::args_os().skip(1));
    Ok(command)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn waiter_command() -> Result<Command, String> {
    Err("Desktop updates are unavailable for this system.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_requires_the_matching_grammar_library() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let exe = format!("ice-desktop{}", std::env::consts::EXE_SUFFIX);
        let target = dir.path().join(&exe);
        let library = libloading::library_filename("ice_grammars");
        std::fs::write(&target, b"original")?;
        for complete in [false, true] {
            let file = tempfile::NamedTempFile::new()?;
            {
                let gz = flate2::write::GzEncoder::new(file.as_file(), flate2::Compression::fast());
                let mut archive = tar::Builder::new(gz);
                let mut append = |name: &Path, contents: &[u8]| -> io::Result<()> {
                    let mut header = tar::Header::new_gnu();
                    header.set_size(contents.len() as u64);
                    header.set_mode(0o755);
                    archive.append_data(&mut header, name, contents)
                };
                append(Path::new(&exe), b"updated")?;
                if complete {
                    append(Path::new(&library), b"parsers")?;
                }
                archive.into_inner()?.finish()?;
            }
            let input = file.into_temp_path();
            let data = std::fs::read(&input)?;
            let download = Download {
                version: "1.2.3".into(),
                notes_url: String::new(),
                file: std::sync::Arc::new(input),
                bytes: data.len() as u64,
                sha256: Sha256::digest(data).into(),
            };
            let staged = stage(&download, &target);
            let installed = dir.path().join("ice-resources/1.2.3").join(&library);
            if complete {
                assert_eq!(std::fs::read(staged?)?, b"updated");
                assert_eq!(std::fs::read(installed)?, b"parsers");
            } else {
                assert!(staged.is_err());
                assert!(!installed.exists());
            }
            assert_eq!(std::fs::read(&target)?, b"original");
        }
        Ok(())
    }

    #[test]
    fn staging_rejects_a_modified_download_without_touching_the_installation() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let target = directory.path().join("ice-desktop");
        std::fs::write(&target, b"original")?;
        let input = tempfile::NamedTempFile::new()?.into_temp_path();
        std::fs::write(&input, b"different")?;
        let dl = Download {
            version: "9.0.0".into(),
            notes_url: String::new(),
            file: std::sync::Arc::new(input),
            bytes: 9,
            sha256: Sha256::digest(b"expected!").into(),
        };
        assert!(stage(&dl, &target).is_err());
        assert_eq!(std::fs::read(&target)?, b"original");
        assert_eq!(directory.path().read_dir()?.count(), 1);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_restart_arguments_round_trip_without_shell_expansion() -> io::Result<()> {
        use std::ffi::{OsStr, OsString};
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::{Foundation::LocalFree, UI::Shell::CommandLineToArgvW};
        use windows::core::PCWSTR;
        let args = [
            "",
            "workspace 中",
            "C:\\with space\\",
            "both\\\"quotes",
            "$(Write-Host 'no')",
        ];
        let mut source = OsString::from("app.exe ");
        source.push(windows_arguments(args.iter().map(OsString::from)));
        let wide = source.encode_wide().chain([0]).collect::<Vec<_>>();
        let mut argc = 0;
        // SAFETY: the source is NUL-terminated; CommandLineToArgvW returns argc valid pointers
        // in a single LocalAlloc allocation. Copy before releasing it.
        let parsed = unsafe {
            let ptr = CommandLineToArgvW(PCWSTR(wide.as_ptr()), &mut argc);
            if ptr.is_null() {
                return Err(io::Error::last_os_error());
            }
            let words = std::slice::from_raw_parts(ptr, argc as usize)
                .iter()
                .map(|w| w.to_string())
                .collect::<Result<Vec<_>, _>>();
            let _ = LocalFree(Some(windows::Win32::Foundation::HLOCAL(ptr.cast())));
            words.map_err(io::Error::other)?
        };
        assert_eq!(
            parsed.iter().skip(1).map(OsStr::new).collect::<Vec<_>>(),
            args.map(OsStr::new)
        );
        Ok(())
    }
}
