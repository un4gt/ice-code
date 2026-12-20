//! Workspace navigation, search, repository details and side-panel views.
use ice::orchestration::{Project, Thread};
use ice_desktop_client::patch;
use ice_desktop_i18n as i18n;
use ice_desktop_platform::updates;
use ice_desktop_syntax as syntax;
use ice_ui::{brand, motion, scrolling, style, titlebar};
use std::path::Path;

pub mod details;
pub mod diff;
pub mod files;
pub mod picker;
pub mod pull_request;
pub mod search;
pub mod sidebar;

struct Scroll {
    id: iced::widget::Id,
    offset: iced::widget::scrollable::AbsoluteOffset,
}

impl Default for Scroll {
    fn default() -> Self {
        Self {
            id: iced::widget::Id::unique(),
            offset: Default::default(),
        }
    }
}

impl Scroll {
    fn restore<M>(&self) -> iced::Task<M> {
        iced::widget::operation::scroll_to(self.id.clone(), self.offset)
    }
}

pub fn conversation_directory<'a>(
    project: Option<&'a Project>,
    thread: Option<&'a Thread>,
) -> Option<&'a Path> {
    thread
        .and_then(|thread| thread.metadata.worktree_path.as_deref())
        .or_else(|| project.map(|project| project.root.as_path()))
}
