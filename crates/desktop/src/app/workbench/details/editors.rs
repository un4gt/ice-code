use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

use ice_code_server::local::{Editor, installed_editors};
use iced::{
    Center, Element, Fill, Task,
    widget::{Space, column, image, row},
};
use shadcn_iced::{icon::lucide, popover::popover_with_width, primitive::Align};

use super::{control, error_text, label};
use crate::app::{
    backend, brand, i18n, scrolling,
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
    macro_rules! color_icon {
        ($name:literal) => {{
            static HANDLE: LazyLock<image::Handle> = LazyLock::new(|| {
                brand::svg_rgba(
                    include_bytes!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../assets/editors/",
                        $name,
                        ".svg"
                    )),
                    32,
                )
            });
            HANDLE.clone()
        }};
    }
    macro_rules! tinted_icon {
        ($name:literal) => {{
            static MASK: LazyLock<brand::SvgMask> = LazyLock::new(|| {
                brand::SvgMask::from_svg(
                    include_bytes!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/../../assets/editors/",
                        $name,
                        ".svg"
                    )),
                    32,
                )
            });
            MASK.tinted(concat!("editor/", $name), cs.text)
        }};
    }
    let handle = match id {
        "vscode" => color_icon!("vscode"),
        "vscode-insiders" => color_icon!("vscode-insiders"),
        "cursor" => tinted_icon!("cursor"),
        "vscodium" => color_icon!("vscodium"),
        "zed" => tinted_icon!("zed"),
        "antigravity" => color_icon!("antigravity"),
        "trae" => tinted_icon!("trae"),
        "kiro" => color_icon!("kiro"),
        "idea" => color_icon!("idea"),
        "aqua" => color_icon!("aqua"),
        "clion" => color_icon!("clion"),
        "datagrip" => color_icon!("datagrip"),
        "dataspell" => color_icon!("dataspell"),
        "goland" => color_icon!("goland"),
        "phpstorm" => color_icon!("phpstorm"),
        "pycharm" => color_icon!("pycharm"),
        "rider" => color_icon!("rider"),
        "rubymine" => color_icon!("rubymine"),
        "rustrover" => color_icon!("rustrover"),
        "webstorm" => color_icon!("webstorm"),
        _ => return lucide::CODE.sized(15).color(cs.muted).into(),
    };
    image::Image::new(handle)
        .width(15)
        .height(15)
        .opacity(cs.opacity.clamp(0.0, 1.0))
        .into()
}
