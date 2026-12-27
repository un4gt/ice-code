use ice_ui::Element;
use iced::{
    Center, Color, ContentFit, Fill, Size, Task,
    advanced::image::Id as ImageId,
    border,
    widget::{
        Space, Stack, button, column, container, image, mouse_area, opaque, row, sensor, text,
    },
    window,
};
use shadcn_iced::{
    icon::lucide,
    primitive::{Layer, Pressable, layer::Animation},
};
use uuid::Uuid;

use super::transcript::media::{ImageState, Original};
use crate::i18n;
pub use ice_desktop_client::gallery::*;
#[derive(Clone, Debug)]
pub enum Event {
    Backdrop(Uuid, Option<image::Handle>),
    LoadDetail(ImageId, Original),
    DetailLoaded(ImageId, Option<image::Handle>),
    Close,
    Step(bool),
    Retry,
    Reveal,
}

#[derive(Clone, Debug)]
pub enum Origin {
    Main,
    Agent,
    SideChat(String),
}

pub struct Gallery {
    pub selection: Selection,
    pub origin: Origin,
    pub request: Uuid,
    capturing: bool,
    background: Option<image::Handle>,
    detail: Option<Detail>,
}

struct Detail {
    preview: ImageId,
    handle: Option<image::Handle>,
    _task: iced::task::Handle,
}

impl Gallery {
    pub fn open(selection: Selection, origin: Origin) -> (Self, Task<Event>) {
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
                origin,
                request,
                capturing: true,
                background: None,
                detail: None,
            },
            capture,
        )
    }

    pub fn backdrop(&mut self, request: Uuid, image: Option<image::Handle>) {
        if request == self.request {
            self.background = image;
            self.capturing = false;
        }
    }

    pub fn step(&mut self, forward: bool) {
        self.detail = None;
        self.selection.step(forward);
    }

    pub fn load_detail(&mut self, id: ImageId, original: Original) -> Task<Event> {
        let (task, cancel) = Task::perform(original.decode(), move |handle| {
            Event::DetailLoaded(id, handle)
        })
        .abortable();
        self.detail = Some(Detail {
            preview: id,
            handle: None,
            _task: cancel.abort_on_drop(),
        });
        task
    }

    pub fn detail_loaded(&mut self, id: ImageId, handle: Option<image::Handle>) {
        if let Some(detail) = &mut self.detail
            && detail.preview == id
        {
            detail.handle = handle;
        }
    }

    pub fn overlay<'a, Parent: Clone + 'a>(
        gallery: Option<&'a Self>,
        base: Element<'a, Parent>,
        markdown: Option<&'a ImageState>,
        viewport: Size,
        map: fn(Event) -> Parent,
    ) -> Element<'a, Parent> {
        let content = gallery
            .filter(|g| !g.capturing)
            .and_then(|g| g.view(markdown, viewport));
        let open = content.is_some();
        Layer::new(
            base,
            content.unwrap_or_else(|| Space::new().into()).map(map),
            open,
        )
        .animation(Animation::None)
        .backdrop(None)
        .on_dismiss(map(Event::Close))
        .into()
    }

    fn view<'a>(
        &'a self,
        markdown: Option<&'a ImageState>,
        viewport: Size,
    ) -> Option<Element<'a, Event>> {
        let pt = i18n::panels();
        let item = self.selection.current()?;
        let multiple = self.selection.items.len() > 1;
        let picture = |handle: image::Handle| {
            image(handle)
                .content_fit(ContentFit::ScaleDown)
                .border_radius(8)
        };
        let media: Element<'_, Event> = if let Source::Diagram(handle) = &item.source {
            picture(handle.clone()).into()
        } else if let Some(ImageState::Ready(preview)) = markdown {
            let id = preview.handle.id();
            if let Some(detail) = &self.detail
                && detail.preview == id
            {
                let handle = detail.handle.as_ref().unwrap_or(&preview.handle);
                picture(handle.clone()).into()
            } else if let Some(original) = &preview.original {
                sensor(picture(preview.handle.clone()))
                    .key(id)
                    .on_show(move |_| Event::LoadDetail(id, original.clone()))
                    .into()
            } else {
                picture(preview.handle.clone()).into()
            }
        } else if let Some(path) = item.source.path().filter(|path| path.is_file()) {
            picture(image::Handle::from_path(path)).into()
        } else if matches!(markdown, Some(ImageState::Deferred)) {
            control(text(i18n::transcript().load_external_image), Event::Retry).into()
        } else if let Some(ImageState::Failed(error)) = markdown {
            column![
                text(error).color(Color::WHITE),
                control(text(i18n::common().retry), Event::Retry)
            ]
            .align_x(Center)
            .spacing(8)
            .into()
        } else if matches!(item.source, Source::Markdown(_) | Source::Html(_)) {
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
                matches!(item.source, Source::Attachment(_)).then(|| ice_ui::tooltip::tooltip(
                    control(lucide::FOLDER_OPEN.sized(13), Event::Reveal)
                        .id("gallery-folder")
                        .padding(3),
                    pt.gallery_show_in_folder
                ))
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
                            text(i18n::common().back).size(13)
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

pub fn blur(shot: window::Screenshot) -> Option<image::Handle> {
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
