use std::path::{Path, PathBuf};

use iced::{
    Center, Element, Fill, Task,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{
    card::{Size, card},
    input::input,
    scroll_area::scroll_area,
};
use t3coder_core::workspace::{self, DirectoryListing};

use crate::app::{
    backend,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Edit(String),
    Browse,
    Enter(PathBuf),
    Listed {
        request: String,
        result: Result<DirectoryListing, String>,
    },
    Open,
    Cancel,
}

pub(super) enum Action {
    None,
    Task(Task<Message>),
    Open(PathBuf),
    Cancel,
}

pub(super) struct Picker {
    input: String,
    cwd: PathBuf,
    listing: Option<DirectoryListing>,
    error: Option<String>,
}

impl Picker {
    pub(super) fn new(path: &Path, cwd: PathBuf) -> (Self, Task<Message>) {
        let state = Self {
            input: directory_input(path),
            cwd,
            listing: None,
            error: None,
        };
        let task = state.browse();
        (state, task)
    }

    fn browse(&self) -> Task<Message> {
        let request = self.input.clone();
        let (path, cwd) = (request.clone(), self.cwd.clone());
        Task::perform(
            backend::blocking(move || workspace::browse(&path, &cwd)),
            move |result| Message::Listed { request, result },
        )
    }

    pub(super) fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Edit(input) => {
                self.input = input;
                self.error = None;
            }
            Message::Browse => return Action::Task(self.browse()),
            Message::Enter(path) => {
                self.input = directory_input(&path);
                self.error = None;
                return Action::Task(self.browse());
            }
            Message::Listed { request, result } if request == self.input => match result {
                Ok(listing) => {
                    self.listing = Some(listing);
                    self.error = None;
                }
                Err(error) => {
                    self.listing = None;
                    self.error = Some(error);
                }
            },
            Message::Listed { .. } => {}
            Message::Open => return Action::Open(PathBuf::from(self.input.trim())),
            Message::Cancel => return Action::Cancel,
        }
        Action::None
    }

    pub(super) fn view(&self, cs: Colors) -> Element<'_, Message> {
        let path = row![
            input("Directory path", &self.input)
                .on_input(Message::Edit)
                .on_submit(Message::Browse)
                .invalid(self.error.is_some())
                .width(Fill),
            style::control("Browse", ButtonStyle::Quiet).on_press(Message::Browse),
        ]
        .spacing(8)
        .align_y(Center);
        let mut list = column![].spacing(3);
        if let Some(listing) = &self.listing {
            if let Some(parent) = listing.parent.parent() {
                list = list.push(
                    style::control_with(
                        text("↑ Parent folder").size(14).width(Fill),
                        ButtonStyle::Quiet,
                    )
                    .width(Fill)
                    .on_press(Message::Enter(parent.to_owned())),
                );
            }
            for directory in &listing.directories {
                let name = directory
                    .file_name()
                    .unwrap_or(directory.as_os_str())
                    .to_string_lossy()
                    .into_owned();
                list = list.push(
                    style::control_with(text(name).size(14).width(Fill), ButtonStyle::Quiet)
                        .width(Fill)
                        .on_press(Message::Enter(directory.clone())),
                );
            }
        }
        let mut body = column![path].spacing(14);
        if let Some(error) = &self.error {
            body = body.push(text(error).size(13).color(cs.danger));
        }
        let open = style::control("Use this folder", ButtonStyle::Primary)
            .disabled(self.input.trim().is_empty())
            .on_press(Message::Open);
        let panel = card()
            .size(Size::Sm)
            .title("Open workspace")
            .action(style::control("Cancel", ButtonStyle::Quiet).on_press(Message::Cancel))
            .content(body.push(scroll_area(list).height(Fill)))
            .footer(row![Space::new().width(Fill), open])
            .width(Fill);
        container(container(panel).max_width(640))
            .padding(28)
            .center_x(Fill)
            .height(Fill)
            .into()
    }
}

fn directory_input(path: &Path) -> String {
    let mut path = path.to_string_lossy().into_owned();
    if !path.ends_with(std::path::MAIN_SEPARATOR) {
        path.push(std::path::MAIN_SEPARATOR);
    }
    path
}
