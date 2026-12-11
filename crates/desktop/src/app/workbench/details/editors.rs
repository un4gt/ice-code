use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

use ice_code_server::local::{Editor, installed_editors};
use iced::{
    Center, Element, Fill, Task,
    widget::{Space, column, row, svg},
};
use shadcn_iced::{icon::lucide, popover::popover_with_width, primitive::Align};

use super::{control, error_text, label};
use crate::app::{
    backend, i18n, scrolling,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Discovered(Result<Vec<Editor>, String>),
    Open(&'static str),
    Opened {
        id: &'static str,
        path: PathBuf,
        result: Result<(), String>,
    },
}

#[derive(Default)]
pub(super) struct Pane {
    editors: Option<Vec<Editor>>,
    loading: bool,
    selected: Option<&'static str>,
    error: Option<String>,
}

impl Pane {
    pub(super) fn discover(&mut self) -> Task<Message> {
        if self.loading || self.editors.is_some() {
            return Task::none();
        }
        self.loading = true;
        Task::perform(
            backend::blocking(|| Ok(installed_editors())),
            Message::Discovered,
        )
    }

    pub(super) fn clear_error(&mut self) {
        self.error = None;
    }

    pub(super) fn update(&mut self, message: Message, path: Option<&Path>) -> Task<Message> {
        match message {
            Message::Discovered(result) => {
                self.loading = false;
                match result {
                    Ok(editors) => self.editors = Some(editors),
                    Err(error) => self.error = Some(error),
                }
            }
            Message::Open(id) => {
                let Some(path) = path.map(Path::to_owned) else {
                    return Task::none();
                };
                let Some(editor) = self
                    .editors
                    .as_ref()
                    .and_then(|options| options.iter().find(|editor| editor.id == id))
                    .cloned()
                else {
                    return Task::none();
                };
                self.error = None;
                let directory = path.clone();
                return Task::perform(
                    backend::blocking(move || editor.open(&directory)),
                    move |result| Message::Opened { id, path, result },
                );
            }
            Message::Opened {
                id,
                path: opened,
                result,
            } => match result {
                Ok(()) => self.selected = Some(id),
                Err(error) if path == Some(opened.as_path()) => self.error = Some(error),
                Err(_) => {}
            },
        }
        Task::none()
    }

    pub(super) fn preferred(&self) -> Option<&Editor> {
        let available = self.editors.as_deref().unwrap_or_default();
        available
            .iter()
            .find(|editor| Some(editor.id) == self.selected)
            .or(available.first())
    }

    pub(super) fn view(&self, cs: Colors) -> Element<'_, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        let available = self.editors.as_deref().unwrap_or_default();
        let preferred = self.preferred();
        let (icon, title) = match preferred {
            Some(editor) => (
                editor_icon(editor.id, cs),
                locale.open_in_editor(editor.label),
            ),
            None => (
                lucide::CODE.sized(15).color(cs.muted).into(),
                pt.open_in_editor.into(),
            ),
        };
        let launch = control(row![icon, label(&title, 31)].spacing(8).align_y(Center))
            .on_press_maybe(preferred.map(|editor| Message::Open(editor.id)));
        let chevron = style::icon_control(lucide::CHEVRON_DOWN, ButtonStyle::Quiet, None);
        let choose: Element<'_, Message> = if available.is_empty() {
            let label = if self.loading {
                pt.finding_local_editors
            } else {
                pt.no_supported_local_editors
            };
            ice_ui::tooltip::tooltip(chevron, label).into()
        } else {
            let options = column(available.iter().map(|editor| {
                let selected = preferred.is_some_and(|current| current.id == editor.id);
                control(
                    row![
                        editor_icon(editor.id, cs),
                        style::ui_text(editor.label)
                            .size(ice_ui::ui_text_size())
                            .width(Fill),
                        selected.then(|| lucide::CHECK.sized(14).color(cs.accent)),
                    ]
                    .spacing(8)
                    .align_y(Center),
                )
                .on_press(Message::Open(editor.id))
                .into()
            }));
            popover_with_width(
                style::control_with(
                    lucide::CHEVRON_DOWN.sized(14).color(cs.muted),
                    ButtonStyle::Plain,
                )
                .size(shadcn_iced::button::Size::IconSm),
                scrolling::vertical(options, |scroll| {
                    scroll.height(
                        (available.len() as f32 * style::scaled(28.0)).min(style::scaled(252.0)),
                    )
                }),
                style::scaled(222.0).min(300.0),
            )
            .align(Align::End)
            .close_on_select(true)
            .animate(false)
            .into()
        };
        column![
            row![launch, choose, Space::new().width(4)].align_y(Center),
            self.error.as_deref().map(|error| error_text(error, cs)),
        ]
        .into()
    }
}

fn editor_icon<'a>(id: &str, cs: Colors) -> Element<'a, Message> {
    macro_rules! icon {
        ($name:literal) => {{
            static HANDLE: LazyLock<svg::Handle> = LazyLock::new(|| {
                svg::Handle::from_memory(
                    include_bytes!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../assets/editors/",
                        $name,
                        ".svg"
                    ))
                    .as_slice(),
                )
            });
            HANDLE.clone()
        }};
    }
    let (handle, monochrome): (svg::Handle, bool) = match id {
        "vscode" => (icon!("vscode"), false),
        "vscode-insiders" => (icon!("vscode-insiders"), false),
        "cursor" => (icon!("cursor"), true),
        "vscodium" => (icon!("vscodium"), false),
        "zed" => (icon!("zed"), true),
        "antigravity" => (icon!("antigravity"), false),
        "trae" => (icon!("trae"), true),
        "kiro" => (icon!("kiro"), false),
        "idea" => (icon!("idea"), false),
        "aqua" => (icon!("aqua"), false),
        "clion" => (icon!("clion"), false),
        "datagrip" => (icon!("datagrip"), false),
        "dataspell" => (icon!("dataspell"), false),
        "goland" => (icon!("goland"), false),
        "phpstorm" => (icon!("phpstorm"), false),
        "pycharm" => (icon!("pycharm"), false),
        "rider" => (icon!("rider"), false),
        "rubymine" => (icon!("rubymine"), false),
        "rustrover" => (icon!("rustrover"), false),
        "webstorm" => (icon!("webstorm"), false),
        _ => return lucide::CODE.sized(15).color(cs.muted).into(),
    };
    let rgb = iced::Color { a: 1.0, ..cs.text };
    svg(handle)
        .width(15)
        .height(15)
        .opacity(cs.opacity)
        .style(move |_, _| svg::Style {
            color: monochrome.then_some(rgb),
        })
        .into()
}
