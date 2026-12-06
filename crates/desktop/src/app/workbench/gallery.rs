use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use iced::{
    Center, Color, ContentFit, Element, Fill, Size, Task, border,
    widget::{Space, Stack, button, column, container, image, mouse_area, opaque, row, text},
    window,
};
use shadcn_iced::{
    icon::lucide,
    primitive::{Layer, Pressable, layer::Animation},
};
use uuid::Uuid;

#[cfg(windows)]
mod zoom_cursor;

use super::{composer::DraftFile, transcript::media::ImageState};
use crate::app::i18n::Locale;

#[derive(Clone, Debug)]
pub(in crate::app) enum Source {
    Draft(DraftFile),
    Attachment(PathBuf),
    Markdown(String),
}

impl Source {
    fn path(&self) -> Option<&Path> {
        match self {
            Self::Draft(file) => Some(file.path()),
            Self::Attachment(path) => Some(path),
            Self::Markdown(_) => None,
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::app) struct Item {
    pub(super) name: String,
    pub(super) source: Source,
}

#[derive(Clone, Debug)]
pub(in crate::app) struct Selection {
    pub(super) items: Arc<[Item]>,
    pub(super) index: usize,
}

impl Selection {
    pub(super) fn current(&self) -> Option<&Item> {
        self.items.get(self.index)
    }

    pub(super) fn step(&mut self, forward: bool) {
        let count = self.items.len();
        if count > 1 {
            self.index = (self.index + if forward { 1 } else { count - 1 }) % count;
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Event {
    Backdrop(Uuid, Option<image::Handle>),
    Close,
    Step(bool),
    Retry,
    Reveal,
}

pub(super) struct Gallery {
    pub(super) selection: Selection,
    pub(super) agent: bool,
    pub(super) request: Uuid,
    capturing: bool,
    background: Option<image::Handle>,
}

impl Gallery {
    pub(super) fn open(selection: Selection, agent: bool) -> (Self, Task<Event>) {
        let request = Uuid::new_v4();
        // Capture the main window before painting the viewer. Only the blurred
        // bitmap lives with the gallery; no screenshots are written to disk.
        let capture = window::oldest().then(move |id| match id {
            Some(id) => window::screenshot(id).then(move |shot| {
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || blur(shot))
                            .await
                            .ok()
                            .flatten()
                    },
                    move |handle| Event::Backdrop(request, handle),
                )
            }),
            None => Task::done(Event::Backdrop(request, None)),
        });
        (
            Self {
                selection,
                agent,
                request,
                capturing: true,
                background: None,
            },
            capture,
        )
    }

    pub(super) fn backdrop(&mut self, request: Uuid, image: Option<image::Handle>) {
        if request == self.request {
            self.background = image;
            self.capturing = false;
        }
    }

    pub(super) fn overlay<'a>(
        gallery: Option<&'a Self>,
        base: Element<'a, super::Message>,
        markdown: Option<&'a ImageState>,
        viewport: Size,
        locale: Locale,
    ) -> Element<'a, super::Message> {
        let content = gallery
            .filter(|g| !g.capturing)
            .and_then(|g| g.view(markdown, viewport, locale));
        let open = content.is_some();
        Layer::new(
            base,
            content
                .unwrap_or_else(|| Space::new().into())
                .map(super::Message::Gallery),
            open,
        )
        .animation(Animation::None)
        .backdrop(None)
        .on_dismiss(super::Message::Gallery(Event::Close))
        .into()
    }

    fn view<'a>(
        &'a self,
        markdown: Option<&'a ImageState>,
        viewport: Size,
        locale: Locale,
    ) -> Option<Element<'a, Event>> {
        let pt = locale.panels();
        let item = self.selection.current()?;
        let multiple = self.selection.items.len() > 1;
        let handle = if let Some(ImageState::Ready(handle)) = markdown {
            Some(handle.clone())
        } else {
            item.source
                .path()
                .filter(|path| path.is_file())
                .map(image::Handle::from_path)
        };
        let media: Element<'_, Event> = if let Some(handle) = handle {
            image(handle)
                .content_fit(ContentFit::ScaleDown)
                .border_radius(8)
                .into()
        } else if let Some(ImageState::Failed(error)) = markdown {
            column![
                text(error).color(Color::WHITE),
                control(text(locale.common().retry), Event::Retry)
            ]
            .align_x(Center)
            .spacing(8)
            .into()
        } else if matches!(item.source, Source::Markdown(_)) {
            text(pt.gallery_loading).color(Color::WHITE).into()
        } else {
            text(pt.gallery_unavailable).color(Color::WHITE).into()
        };
        let label = if multiple {
            format!(
                "{} ({}/{})",
                item.name,
                self.selection.index + 1,
                self.selection.items.len()
            )
        } else {
            item.name.clone()
        };
        let inset = (viewport.width * 0.04).clamp(10.0, 52.0);
        let media_width =
            (viewport.width - 2.0 * inset - if multiple { 88.0 } else { 0.0 }).max(1.0);
        let picture = column![
            opaque(
                container(media)
                    .max_width(media_width)
                    .max_height((viewport.height * 0.86).min((viewport.height - 100.0).max(1.0)))
            ),
            row![
                text(label).size(12).color(Color::WHITE.scale_alpha(0.84)),
                matches!(item.source, Source::Attachment(_)).then(
                    || shadcn_iced::tooltip::tooltip(
                        control(lucide::FOLDER_OPEN.sized(13), Event::Reveal)
                            .id("gallery-folder")
                            .padding(3),
                        pt.gallery_show_in_folder
                    )
                )
            ]
            .spacing(5)
            .align_y(Center),
        ]
        .max_width(media_width)
        .spacing(8)
        .align_x(Center);
        let scrim = mouse_area(
            container(Space::new())
                .width(Fill)
                .height(Fill)
                .style(|_| container::background(Color::BLACK.scale_alpha(0.68))),
        )
        .on_press(Event::Close);
        let mut layers = Stack::new().width(Fill).height(Fill);
        if let Some(background) = &self.background {
            layers = layers.push(
                image(background.clone())
                    .width(Fill)
                    .height(Fill)
                    .content_fit(ContentFit::Cover),
            );
        }
        layers = layers
            .push(scrim)
            .push(container(picture).center(Fill))
            .push(
                container(
                    control(
                        row![
                            lucide::ARROW_LEFT.sized(16),
                            text(locale.common().back).size(13)
                        ]
                        .spacing(5)
                        .align_y(Center),
                        Event::Close,
                    )
                    .id("gallery-back"),
                )
                .padding(inset),
            );
        if multiple {
            layers = layers.push(
                container(
                    row![
                        control(lucide::CHEVRON_LEFT.sized(20), Event::Step(false))
                            .id("gallery-previous"),
                        Space::new().width(Fill),
                        control(lucide::CHEVRON_RIGHT.sized(20), Event::Step(true))
                            .id("gallery-next"),
                    ]
                    .align_y(Center),
                )
                .padding([0.0, inset])
                .center_y(Fill),
            );
        }
        Some(layers.into())
    }
}

fn control<'a>(content: impl Into<Element<'a, Event>>, event: Event) -> Pressable<'a, Event> {
    Pressable::new(content)
        .focusable(true)
        .padding([7, 10])
        .on_press(event)
        .style(|_, status| button::Style {
            background: Some(
                Color::BLACK
                    .scale_alpha(if status == button::Status::Hovered {
                        0.80
                    } else {
                        0.56
                    })
                    .into(),
            ),
            text_color: Color::WHITE,
            border: border::rounded(20),
            ..Default::default()
        })
}

pub(super) fn thumbnail<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    event: M,
) -> Element<'a, M> {
    let button = Pressable::new(content).focusable(true).on_press(event);
    #[cfg(windows)]
    {
        iced::widget::hover(
            button.interaction(iced::mouse::Interaction::Hidden),
            iced::widget::canvas(zoom_cursor::ZoomCursor)
                .width(Fill)
                .height(Fill),
        )
    }
    #[cfg(not(windows))]
    button.interaction(iced::mouse::Interaction::ZoomIn).into()
}

pub(super) fn blur(shot: window::Screenshot) -> Option<image::Handle> {
    let rgba = ::image::ImageBuffer::<::image::Rgba<u8>, _>::from_raw(
        shot.size.width,
        shot.size.height,
        shot.rgba.as_ref(),
    )?;
    if rgba.width() == 0 || rgba.height() == 0 {
        return None;
    }
    let scale = (640.0 / rgba.width().max(rgba.height()) as f32).min(1.0);
    let small = ::image::imageops::thumbnail(
        &rgba,
        (rgba.width() as f32 * scale).round().max(1.0) as u32,
        (rgba.height() as f32 * scale).round().max(1.0) as u32,
    );
    let pixels = ::image::imageops::blur(&small, (4.0 * shot.scale_factor * scale).max(1.0));
    Some(image::Handle::from_rgba(
        pixels.width(),
        pixels.height(),
        pixels.into_raw(),
    ))
}
