#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod cli;
#[cfg(any(windows, test))]
mod path;
mod payload;
#[cfg(windows)]
mod ui;

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    match run_windows() {
        Ok(code) => code,
        Err(error) => {
            report_error(&error);
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> ExitCode {
    match cli::parse_args(std::env::args_os().skip(1)) {
        cli::Mode::VerifyPayload => match verify_self() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("ice-setup: {error}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("ice-setup is only supported on Windows.");
            ExitCode::FAILURE
        }
    }
}

fn verify_self() -> Result<(), String> {
    let exe =
        std::env::current_exe().map_err(|e| format!("Cannot locate installer binary: {e}"))?;
    let meta = payload::verify_payload(&exe).map_err(|e| e.to_string())?;
    println!("ice-setup {} ({} bytes)", meta.version, meta.len);
    Ok(())
}

#[cfg(windows)]
fn run_windows() -> Result<ExitCode, String> {
    use std::{
        env,
        ffi::OsString,
        fs,
        path::PathBuf,
        process::Command,
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    let mode = cli::parse_args(env::args_os().skip(1));
    if mode == cli::Mode::VerifyPayload {
        verify_self()?;
        return Ok(ExitCode::SUCCESS);
    }

    let current_exe =
        env::current_exe().map_err(|e| format!("Cannot locate installer executable: {e}"))?;
    let meta = payload::read_metadata(&current_exe)
        .map_err(|e| format!("Failed to read embedded Velopack installer: {e}"))?;

    let forward_args: Vec<OsString> = match mode {
        cli::Mode::VerifyPayload => unreachable!(),
        cli::Mode::Passthrough(args) => args,
        cli::Mode::Interactive(extra_args) => {
            let local_app_data = env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from);
            let default_dir =
                path::default_install_dir(path::detected_existing_install(), local_app_data)
                    .unwrap_or_else(|| PathBuf::from(r"C:\IceCode"));
            let Some(chosen) = ui::prompt_install_directory(&meta.version, default_dir)? else {
                return Ok(ExitCode::SUCCESS);
            };
            let mut args = Vec::with_capacity(extra_args.len() + 2);
            args.push(OsString::from("--installto"));
            args.push(chosen.into_os_string());
            args.extend(extra_args);
            args
        }
    };

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_dir = env::temp_dir().join(format!("ice-setup-{}-{stamp}", std::process::id()));
    let inner_setup = temp_dir.join("IceCode-win-Setup.exe");
    payload::extract_payload(&current_exe, &inner_setup)
        .map_err(|e| format!("Failed to extract embedded Velopack installer: {e}"))?;

    let status_result = Command::new(&inner_setup)
        .args(&forward_args)
        .spawn()
        .and_then(|mut child| child.wait());

    // Best-effort cleanup of the extracted temporary Velopack Setup.exe.
    for attempt in 0..6 {
        let _ = fs::remove_file(&inner_setup);
        if fs::remove_dir_all(&temp_dir).is_ok() || !temp_dir.exists() {
            break;
        }
        if attempt < 5 {
            thread::sleep(Duration::from_millis(100));
        }
    }

    let status = status_result.map_err(|e| format!("Failed to run Velopack installer: {e}"))?;
    let code = status
        .code()
        .and_then(|value| u8::try_from(value).ok())
        .map(ExitCode::from)
        .unwrap_or_else(|| {
            if status.success() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        });
    Ok(code)
}

#[cfg(windows)]
fn report_error(message: &str) {
    let mode = cli::parse_args(std::env::args_os().skip(1));
    match mode {
        cli::Mode::VerifyPayload | cli::Mode::Passthrough(_) => {
            eprintln!("ice-setup: {message}");
        }
        cli::Mode::Interactive(_) => {
            ui::show_error_box(message);
        }
    }
}
