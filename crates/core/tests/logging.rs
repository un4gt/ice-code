#![cfg(feature = "logging")]

use ice::logging::{self, Component, LogLevel};
use std::{env, fs, io, process::Command};

// A process-wide subscriber must not leak into other test cases.
#[test]
fn desktop_can_reenable_logging_and_filters_dependency_events() -> io::Result<()> {
    if env::var_os("RUST_LOG").is_some() {
        let status = Command::new(env::current_exe()?)
            .env_remove("RUST_LOG")
            .status()?;
        assert!(status.success());
        return Ok(());
    }
    let data = tempfile::tempdir()?;
    let component = Component::Desktop(LogLevel::None);
    let guard = logging::init(data.path(), component, None);
    for (level, marker) in [
        (LogLevel::None, "initially off"),
        (LogLevel::Debug, "enabled"),
        (LogLevel::Info, "reduced"),
        (LogLevel::None, "off again"),
        (LogLevel::Trace, "resumed"),
    ] {
        logging::set_desktop_level(level)?;
        tracing::debug!(target: "ice_desktop_app", marker, "probe");
        tracing::error!(target: "third_party", "private dependency message");
    }
    drop(guard);
    let mut contents = String::new();
    for entry in fs::read_dir(component.directory(data.path()))? {
        contents.push_str(&fs::read_to_string(entry?.path())?);
    }
    assert!(contents.contains("enabled"));
    assert!(contents.contains("resumed"));
    assert!(!contents.contains("initially off"));
    assert!(!contents.contains("off again"));
    assert!(!contents.contains("reduced"));
    assert!(!contents.contains("private dependency message"));
    Ok(())
}
