use ice::orchestration::{Attachment, AttachmentKind};
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;

pub fn valid_name(name: &str) -> bool {
    !name.contains(['/', '\\', ':'])
        && matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
}

pub fn original(root: &Path, attachment: &Attachment) -> Option<PathBuf> {
    valid_name(&attachment.name).then(|| {
        root.join(attachment.id.to_string())
            .join("original")
            .join(&attachment.name)
    })
}

#[derive(Clone, Copy)]
pub struct Storage<'a> {
    pub userdata: &'a Path,
    pub environment_id: Uuid,
}

pub struct ThreadStorage<'a> {
    pub attachments: Storage<'a>,
    pub image_directories: Vec<PathBuf>,
}

impl Storage<'_> {
    pub fn attachment_file(&self, attachment: &Attachment) -> Option<PathBuf> {
        original(&self.userdata.join("attachments"), attachment)
    }

    pub fn attachment_preview(&self, attachment: &Attachment) -> Option<PathBuf> {
        (attachment.kind == AttachmentKind::Image).then(|| {
            self.userdata
                .join("attachments")
                .join(attachment.id.to_string())
                .join("preview.png")
        })
    }
}
