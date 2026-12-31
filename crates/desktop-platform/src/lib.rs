//! Desktop OS integration, notifications and shared platform types.
#![cfg(any(windows, target_os = "linux"))]

#[cfg(windows)]
pub mod accessibility;
pub mod activation;
pub mod cli;
#[cfg(windows)]
pub mod clipboard;
pub mod file_actions;
pub mod memory;
#[cfg(windows)]
pub mod native;
pub mod notifications;
#[cfg(windows)]
pub mod private_data;
pub mod updates;

#[derive(Clone, Debug)]
pub enum DraftFile {
    Selected(std::path::PathBuf),
    Restored {
        directory: std::sync::Arc<tempfile::TempDir>,
        path: std::path::PathBuf,
    },
    #[cfg(windows)]
    Pasted(std::sync::Arc<tempfile::TempPath>),
}

impl DraftFile {
    /// Keep the original name and a private copy for as long as any draft uses it.
    pub fn restore(
        attachment: &ice::orchestration::Attachment,
        input: impl std::io::Read,
    ) -> std::io::Result<Self> {
        use ice::client::{MAX_ATTACHMENT_BYTES, valid_attachment_name};
        use std::io;
        if !valid_attachment_name(&attachment.name) || attachment.bytes > MAX_ATTACHMENT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid attachment name or size",
            ));
        }
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(&attachment.name);
        let mut output = std::fs::File::create_new(&path)?;
        let bytes = io::copy(&mut input.take(attachment.bytes + 1), &mut output)?;
        if bytes != attachment.bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Attachment size changed",
            ));
        }
        Ok(Self::Restored {
            directory: directory.into(),
            path,
        })
    }

    pub fn is_image(&self) -> bool {
        image::ImageFormat::from_path(self.path()).is_ok()
    }

    pub fn path(&self) -> &std::path::Path {
        match self {
            Self::Selected(path) | Self::Restored { path, .. } => path,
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
