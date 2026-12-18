use ice_desktop_platform::DraftFile;
use ice_ui::Element;
use shadcn_iced::primitive::Pressable;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(windows)]
mod zoom_cursor;

#[derive(Clone, Debug)]
pub enum Source {
    Draft(DraftFile),
    Attachment(PathBuf),
    Markdown(String),
    Html(String),
    Diagram(iced::widget::image::Handle),
}

impl Source {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Draft(file) => Some(file.path()),
            Self::Attachment(path) => Some(path),
            Self::Markdown(_) | Self::Html(_) | Self::Diagram(_) => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub name: String,
    pub source: Source,
}

#[derive(Clone, Debug)]
pub struct Selection {
    pub items: Arc<[Item]>,
    pub index: usize,
}

impl Selection {
    pub fn current(&self) -> Option<&Item> {
        self.items.get(self.index)
    }

    pub fn step(&mut self, forward: bool) {
        let count = self.items.len();
        if count > 1 {
            self.index = (self.index + if forward { 1 } else { count - 1 }) % count;
        }
    }
}

pub fn thumbnail<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    event: M,
) -> Element<'a, M> {
    let button = Pressable::new(content).focusable(true).on_press(event);
    #[cfg(windows)]
    {
        iced::widget::hover(
            button.interaction(iced::mouse::Interaction::Hidden),
            iced::widget::canvas(zoom_cursor::ZoomCursor)
                .width(iced::Fill)
                .height(iced::Fill),
        )
    }
    #[cfg(not(windows))]
    button.interaction(iced::mouse::Interaction::ZoomIn).into()
}
