//! Desktop application and session orchestration.
#![cfg(any(target_os = "windows", target_os = "linux"))]

mod app;

#[cfg(windows)]
pub use app::cleanup_cli_on_uninstall;
pub use app::run;
pub use ice_desktop_syntax::check_grammars;
