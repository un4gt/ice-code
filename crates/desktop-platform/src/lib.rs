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
    let task = std::any::type_name_of_val(&work);
    let queued = std::time::Instant::now();
    let span = tracing::debug_span!("blocking", task).or_current();
    let worker = span.clone();
    tracing::trace!(parent: &span, "task queued");
    let result = tokio::task::spawn_blocking(move || {
        let _entered = worker.enter();
        let started = std::time::Instant::now();
        tracing::debug!(queue_ms = queued.elapsed().as_millis(), "task started");
        let result = work();
        let elapsed_ms = started.elapsed().as_millis();
        match &result {
            Ok(_) => tracing::debug!(elapsed_ms, "task completed"),
            Err(error) => tracing::debug!(elapsed_ms, kind = ?error.kind(), "task failed"),
        }
        result
    }).await.map_err(|error| {
        tracing::error!(parent: &span, task, panic = error.is_panic(), "could not join desktop task");
        error.to_string()
    })?;
    result.map_err(|error| error.to_string())
}
