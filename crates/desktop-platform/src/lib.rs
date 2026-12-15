//! Desktop OS integration, notifications and shared platform types.
#![cfg(any(windows, target_os = "linux"))]

#[cfg(windows)]
pub mod accessibility;
pub mod activation;
pub mod cli;
#[cfg(windows)]
pub mod clipboard;
pub mod file_actions;
#[cfg(windows)]
pub mod native;
pub mod notifications;
pub mod updates;

#[derive(Clone, Debug)]
pub enum DraftFile {
    Selected(std::path::PathBuf),
    #[cfg(windows)]
    Pasted(std::sync::Arc<tempfile::TempPath>),
}

impl DraftFile {
    pub fn is_image(&self) -> bool {
        image::ImageFormat::from_path(self.path()).is_ok()
    }

    pub fn path(&self) -> &std::path::Path {
        match self {
            Self::Selected(path) => path,
            #[cfg(windows)]
            Self::Pasted(path) => path,
        }
    }
}

pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}
