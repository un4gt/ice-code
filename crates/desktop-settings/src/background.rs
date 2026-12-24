//! One device-local image shared by all themes and workspaces.
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use ice_desktop_client::images::{IMAGE_BYTES, decode_with_bounds};
use ice_desktop_platform::blocking;
use ice_ui::Element;
use iced::{
    Center, ContentFit, Fill, Length, Rectangle, Renderer, Size, Task, Theme,
    advanced::{Layout, Renderer as _, Widget, layout, mouse, renderer, widget::Tree},
    widget::{Space, column, container, image, image::Handle, row, slider, stack},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::switch::switch;
use uuid::Uuid;

use super::{
    Action, Message as SettingsMessage, Settings, group_keyed, i18n,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(super) struct Config {
    id: Uuid,
    opacity: u8,
    #[serde(default)]
    fit: bool,
}

#[derive(Clone, Debug)]
pub enum Message {
    Choose,
    Loaded(Uuid, Result<Option<Handle>, String>),
    Opacity(u8),
    SaveOpacity(Option<u8>),
    Fit(bool),
    Remove,
}

pub(super) struct State {
    directory: PathBuf,
    pub(super) saved: Option<Config>,
    image: Option<Handle>,
    pending: Option<Uuid>,
    preview: Option<u8>,
}

struct Wallpaper {
    handle: Handle,
    fit: ContentFit,
    opacity: f32,
}

impl<M> Widget<M, Theme, Renderer> for Wallpaper {
    fn size(&self) -> Size<Length> {
        Size::new(Fill, Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.resolve(Fill, Fill, Size::ZERO))
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let Some(clip) = layout.bounds().intersection(viewport) else {
            return;
        };
        // Cover can extend outside the chat column. TinySkia clips raster
        // images to the renderer layer, not to the image widget's bounds.
        renderer.with_layer(clip, |renderer| {
            image::draw(
                renderer,
                layout,
                &self.handle,
                None,
                Default::default(),
                self.fit,
                image::FilterMethod::Linear,
                Default::default(),
                self.opacity,
                1.0,
            );
        });
    }
}

impl State {
    pub(super) fn new(userdata: &Path, saved: Option<Config>) -> Self {
        Self {
            directory: userdata.join("chat-backgrounds"),
            saved,
            image: None,
            pending: None,
            preview: None,
        }
    }

    pub(super) fn sync(&mut self, saved: Option<Config>) {
        if self.saved.map(|s| s.id) != saved.map(|s| s.id) {
            self.image = None;
            self.preview = None;
            self.pending = None;
            if let Some(previous) = self.saved {
                let _ = fs::remove_file(self.directory.join(previous.id.to_string()));
            }
        }
        self.saved = saved;
    }

    pub(super) fn cancel_import(&mut self) {
        // A new selection may still be in the file picker when defaults are restored.
        if self.pending != self.saved.map(|config| config.id) {
            self.pending = None;
        }
    }

    fn opacity(&self) -> u8 {
        self.preview
            .or_else(|| self.saved.map(|s| s.opacity))
            .unwrap_or(18)
            .min(100)
    }

    fn image<'a, M: 'a>(&self) -> Element<'a, M> {
        if let Some(handle) = &self.image
            && self.opacity() > 0
        {
            let fit = if self.saved.is_some_and(|s| s.fit) {
                ContentFit::Contain
            } else {
                ContentFit::Cover
            };
            return Element::new(Wallpaper {
                handle: handle.clone(),
                fit,
                opacity: f32::from(self.opacity()) / 100.0,
            });
        }
        Space::new().width(Fill).height(Fill).into()
    }

    pub(super) fn view(
        &self,
        cs: Colors,
        typography: super::typography::Typography,
    ) -> Element<'_, SettingsMessage> {
        let t = i18n::settings();
        let common = i18n::common();
        let msg = SettingsMessage::Background;
        let choose = if self.pending.is_some() {
            common.loading
        } else if self.saved.is_some() {
            t.replace_background
        } else {
            t.choose_background
        };
        let mut controls = row![
            style::control(choose, ButtonStyle::Outline)
                .on_press_maybe(self.pending.is_none().then(|| msg(Message::Choose))),
        ]
        .align_y(Center)
        .spacing(8);
        if self.saved.is_some() {
            controls = controls.push(
                style::control(common.remove, ButtonStyle::Quiet).on_press(msg(Message::Remove)),
            );
        }
        let mut body = column![].spacing(12);
        if let Some(saved) = self.saved {
            if self.image.is_some() {
                let preview = container(stack![
                    self.image(),
                    container(
                        style::ui_text(t.chat_background_preview)
                            .font(typography.chat_font.font())
                            .size(typography.chat_size())
                            .color(cs.text)
                    )
                    .padding(16)
                    .align_bottom(Fill)
                ])
                .style(move |_| container::Style::default().background(cs.background))
                .width(Fill)
                .height(120)
                .clip(true);
                body = body.push(preview).push(
                    row![
                        style::ui_text(t.background_opacity).size(style::text_sm()),
                        slider(
                            0..=100,
                            self.opacity(),
                            |value| SettingsMessage::Background(Message::Opacity(value))
                        )
                        .on_release(msg(Message::SaveOpacity(None))),
                        style::ui_text(format!("{}%", self.opacity()))
                            .size(style::text_sm())
                            .width(44)
                    ]
                    .spacing(12)
                    .align_y(Center),
                );
                controls = controls.push(Space::new().width(Fill)).push(
                    switch(saved.fit)
                        .label(t.background_fit)
                        .on_toggle(|value| SettingsMessage::Background(Message::Fit(value))),
                );
            } else if self.pending.is_none() {
                body = body.push(
                    style::ui_text(t.background_unavailable)
                        .size(style::text_sm())
                        .color(cs.danger),
                );
            }
        }
        body = body.push(controls).push(
            style::ui_text(t.chat_background_hint)
                .size(style::text_xs())
                .color(cs.muted),
        );
        group_keyed(
            "Chat background",
            t.chat_background,
            container(body).padding(14).width(Fill),
        )
    }
}

impl Settings {
    pub fn chat_background<'a, M: 'a>(&self) -> Element<'a, M> {
        self.background.image()
    }

    pub fn load_background(&mut self) -> Task<SettingsMessage> {
        let Some(saved) = self.background.saved else {
            return Task::none();
        };
        let path = self.background.directory.join(saved.id.to_string());
        self.background.pending = Some(saved.id);
        Task::perform(
            blocking(move || read_image(&path, None).map(Some)),
            move |result| SettingsMessage::Background(Message::Loaded(saved.id, result)),
        )
    }

    pub(super) fn update_background(&mut self, message: Message) -> Action {
        match message {
            Message::Choose => {
                if self.background.pending.is_some() {
                    return Action::None;
                }
                let id = Uuid::new_v4();
                let directory = self.background.directory.clone();
                self.background.pending = Some(id);
                let title = i18n::settings().choose_background;
                return Action::Task(Task::perform(
                    blocking(move || {
                        let Some(path) = rfd::FileDialog::new()
                            .set_title(title)
                            .add_filter("PNG, JPEG, WebP", &["png", "jpg", "jpeg", "webp"])
                            .pick_file()
                        else {
                            return Ok(None);
                        };
                        fs::create_dir_all(&directory)?;
                        read_image(&path, Some(&directory.join(id.to_string()))).map(Some)
                    }),
                    move |result| SettingsMessage::Background(Message::Loaded(id, result)),
                ));
            }
            Message::Loaded(id, result) => {
                let current = self.background.saved.is_some_and(|s| s.id == id);
                if self.background.pending != Some(id) {
                    if !current && matches!(result, Ok(Some(_))) {
                        let _ = fs::remove_file(self.background.directory.join(id.to_string()));
                    }
                    return Action::None;
                }
                self.background.pending = None;
                match result {
                    Ok(Some(handle)) => {
                        if !current {
                            let saved = Config {
                                id,
                                opacity: self.background.opacity(),
                                fit: self.background.saved.is_some_and(|s| s.fit),
                            };
                            if let Err(error) =
                                self.edit_device(|device| device.chat_background = Some(saved))
                            {
                                let _ =
                                    fs::remove_file(self.background.directory.join(id.to_string()));
                                self.set_error(error.to_string());
                                return Action::None;
                            }
                        }
                        self.background.image = Some(handle);
                    }
                    Ok(None) => {}
                    Err(error) => self.set_error(format!(
                        "{} · {error}",
                        i18n::settings().background_unavailable
                    )),
                }
            }
            Message::Remove => return self.change(|device| device.chat_background = None),
            Message::Fit(value) => {
                return self.change(|device| {
                    if let Some(config) = &mut device.chat_background {
                        config.fit = value;
                    }
                });
            }
            Message::Opacity(value) => {
                self.background.preview = Some(value);
                // Arrow keys and Ctrl+wheel change the slider without a release event.
                return Action::Task(Task::perform(
                    tokio::time::sleep(std::time::Duration::from_millis(300)),
                    move |_| SettingsMessage::Background(Message::SaveOpacity(Some(value))),
                ));
            }
            Message::SaveOpacity(expected) => {
                if expected.is_some() && expected != self.background.preview {
                    return Action::None;
                }
                if let Some(value) = self.background.preview.take() {
                    return self.change(|device| {
                        if let Some(config) = &mut device.chat_background {
                            config.opacity = value;
                        }
                    });
                }
            }
        }
        Action::None
    }
}

fn read_image(path: &Path, copy_to: Option<&Path>) -> io::Result<Handle> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || metadata.len() > IMAGE_BYTES as u64 {
        return Err(io::Error::other(i18n::settings().chat_background_hint));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > IMAGE_BYTES
        || !matches!(
            ::image::guess_format(&bytes),
            Ok(::image::ImageFormat::Png | ::image::ImageFormat::Jpeg | ::image::ImageFormat::WebP)
        )
    {
        return Err(io::Error::other(i18n::settings().chat_background_hint));
    }
    // Stage the exact bytes being decoded. Failed imports never replace the current image.
    let staged = if let Some(target) = copy_to {
        let directory = target
            .parent()
            .ok_or_else(|| io::Error::other("Missing image directory"))?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        Some((file, target))
    } else {
        None
    };
    let handle = decode_with_bounds(bytes, false, 2560, 1600, false).map_err(io::Error::other)?;
    if let Some((file, target)) = staged {
        file.persist_noclobber(target).map_err(|err| err.error)?;
    }
    Ok(handle)
}

#[cfg(test)]
#[tokio::test]
async fn background_survives_restart_and_invalid_replacement_but_not_removal()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let mut settings = Settings::load_for_test(temp.path());
    let source = temp.path().join("moon.png");
    ::image::RgbImage::new(10, 12).save(&source)?;
    let id = Uuid::new_v4();
    fs::create_dir_all(&settings.background.directory)?;
    let copy = settings.background.directory.join(id.to_string());
    let image = read_image(&source, Some(&copy))?;
    settings.background.pending = Some(id);
    let _ = settings.update_background(Message::Loaded(id, Ok(Some(image))));
    let _ = settings.update_background(Message::Opacity(31));
    let _ = settings.update_background(Message::SaveOpacity(None));
    let _ = settings.update_background(Message::Fit(true));
    fs::write(&source, b"not an image")?;
    assert!(read_image(&source, Some(&copy)).is_err());
    let mut restored = Settings::load_for_test(temp.path());
    let saved = restored.background.saved.ok_or("lost background config")?;
    assert_eq!(saved.id, id);
    assert!(saved.fit);
    assert_eq!(saved.opacity, 31);
    let late_result = read_image(&copy, None)?;
    restored.background.pending = Some(id);
    let _ = restored.update_background(Message::Remove);
    let _ = restored.update_background(Message::Loaded(id, Ok(Some(late_result))));
    assert!(restored.background.image.is_none());
    assert!(!copy.exists());
    assert_eq!(fs::read(&source)?, b"not an image");

    let import = Uuid::new_v4();
    restored.background.pending = Some(import);
    let _ = restored.update(SettingsMessage::RestoreDefaults);
    let late_copy = restored.background.directory.join(import.to_string());
    ::image::RgbImage::new(10, 12).save(&source)?;
    let image = read_image(&source, Some(&late_copy))?;
    let _ = restored.update_background(Message::Loaded(import, Ok(Some(image))));
    assert!(!late_copy.exists());
    assert!(source.exists());
    assert!(
        Settings::load_for_test(temp.path())
            .background
            .saved
            .is_none()
    );
    Ok(())
}
