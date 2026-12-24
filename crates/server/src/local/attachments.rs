use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

use ice::orchestration::{Attachment, AttachmentKind, Thread};
use ice_workspace::attachments::ThreadStorage;
use image::{ImageReader, Limits};
use tempfile::{Builder, TempDir};
use uuid::Uuid;

use super::{Orchestration, ProviderDriver, Session};

pub use ice::client::{MAX_ATTACHMENT_BYTES, MAX_ATTACHMENTS};

pub(crate) struct StagedAttachments {
    pub(crate) files: Vec<Attachment>,
    directories: Vec<TempDir>,
}

impl StagedAttachments {
    pub(super) fn stage(root: &Path, paths: Vec<PathBuf>) -> io::Result<Self> {
        if paths.len() > MAX_ATTACHMENTS {
            return Err(invalid(format!(
                "Select up to {MAX_ATTACHMENTS} attachments per message"
            )));
        }
        let mut staged = Self {
            files: Vec::new(),
            directories: Vec::new(),
        };
        for source in paths {
            let name = source
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| valid_name(name))
                .ok_or_else(|| invalid("The attachment must have a valid UTF-8 filename"))?;
            // Inspect before opening so a FIFO, socket or device cannot block the file picker.
            if !source.metadata()?.is_file() {
                return Err(invalid(format!("{name} is not a regular file")));
            }
            let input = File::open(&source)?;
            let metadata = input.metadata()?;
            if !metadata.is_file() || metadata.len() > MAX_ATTACHMENT_BYTES {
                return Err(invalid(format!(
                    "{name} must be a regular file of at most 16 MiB"
                )));
            }
            fs::create_dir_all(root)?;
            let id = Uuid::new_v4();
            let directory = Builder::new()
                .prefix(&id.to_string())
                .rand_bytes(0)
                .tempdir_in(root)?;
            let original = directory.path().join("original");
            fs::create_dir(&original)?;
            let path = original.join(name);
            let mut file = File::create_new(&path)?;
            let bytes = io::copy(&mut input.take(MAX_ATTACHMENT_BYTES + 1), &mut file)?;
            if bytes > MAX_ATTACHMENT_BYTES {
                return Err(invalid(format!("{name} exceeds 16 MiB")));
            }
            file.sync_all()?;
            drop(file);
            let kind = if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(is_image_extension)
            {
                thumbnail(&path, &directory.path().join("preview.png"))
                    .map_err(|error| invalid(format!("Could not read image {name}: {error}")))?;
                AttachmentKind::Image
            } else {
                AttachmentKind::File
            };
            staged.files.push(Attachment {
                id,
                name: name.to_owned(),
                kind,
                bytes,
                mime_type: None,
            });
            staged.directories.push(directory);
        }
        Ok(staged)
    }

    // After the workspace commit, these directories belong to the persisted run.
    pub(crate) fn keep(self) {
        for directory in self.directories {
            let _ = directory.keep();
        }
    }

    pub(crate) fn new_upload(root: &Path, attachment: Attachment) -> io::Result<(Self, File)> {
        if !valid_name(&attachment.name) {
            return Err(invalid("Invalid attachment name"));
        }
        fs::create_dir_all(root)?;
        let directory = Builder::new()
            .prefix(&attachment.id.to_string())
            .rand_bytes(0)
            .tempdir_in(root)?;
        let original = directory.path().join("original");
        fs::create_dir(&original)?;
        let file = File::create_new(original.join(&attachment.name))?;
        Ok((
            Self {
                files: vec![attachment],
                directories: vec![directory],
            },
            file,
        ))
    }

    pub(crate) fn preview_uploaded_image(&self) -> io::Result<()> {
        let file = &self.files[0];
        if file.kind == AttachmentKind::Image {
            let directory = self.directories[0].path();
            thumbnail(
                &directory.join("original").join(&file.name),
                &directory.join("preview.png"),
            )
            .map_err(|error| invalid(format!("Could not read image {}: {error}", file.name)))?;
        }
        Ok(())
    }
}

fn thumbnail(path: &Path, preview: &Path) -> image::ImageResult<()> {
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader.decode()?.thumbnail(480, 360).save(preview)
}

fn is_image_extension(extension: &str) -> bool {
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp"
    )
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

pub(crate) use ice_workspace::attachments::{original, valid_name};

impl Orchestration {
    pub(crate) fn thread_image_directories(&self, thread: &Thread) -> Vec<PathBuf> {
        use crate::provider::antigravity::profile;

        let id = &thread.model.instance_id;
        let Some(native) = thread
            .native_id
            .as_deref()
            .and_then(|id| Uuid::try_parse(id).ok())
        else {
            return Vec::new();
        };
        if !self
            .catalog
            .borrow()
            .get(id)
            .is_some_and(|provider| provider.driver == ProviderDriver::Antigravity)
        {
            return Vec::new();
        }
        let directory = |environment_auth| {
            profile::active_root(self.userdata(), id, environment_auth)
                .join(profile::app_data_name(environment_auth))
                .join("brain")
                .join(native.to_string())
        };
        // Only the built-in instance can use the CLI profile. History may load
        // before runtime detection or after switching to the managed profile.
        let mut directories = vec![directory(false)];
        if id == "antigravity" {
            directories.push(directory(true));
        }
        directories
    }
}

impl Session {
    pub fn thread_storage(&self, thread: Option<&Thread>) -> ThreadStorage<'_> {
        ThreadStorage {
            attachments: self.attachment_storage(),
            image_directories: thread
                .map(|thread| self.0.thread_image_directories(thread))
                .unwrap_or_default(),
        }
    }

    pub fn attachment_storage(&self) -> ice_workspace::attachments::Storage<'_> {
        ice_workspace::attachments::Storage {
            userdata: self.data_directory(),
            environment_id: self.environment().id,
        }
    }

    pub fn attachment_file(&self, attachment: &Attachment) -> Option<PathBuf> {
        self.attachment_storage().attachment_file(attachment)
    }

    pub fn attachment_preview(&self, attachment: &Attachment) -> Option<PathBuf> {
        self.attachment_storage().attachment_preview(attachment)
    }
}
