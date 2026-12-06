use std::{
    cell::RefCell,
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

use ice::orchestration::Workspace;
use iced::{
    Center, Element, Pixels, border,
    widget::{column, container, markdown, rich_text, row, text, text::Wrapping},
};
use shadcn_iced::{
    code_block::{Size, code_block},
    font,
    icon::lucide,
    primitive::Pressable,
    theme::tokens,
};
use uuid::Uuid;

use super::super::gallery;
use super::{Message, media};
use crate::app::{
    i18n,
    settings::typography::Typography,
    style::{self, ButtonStyle, Colors},
};

pub(super) const LINE_HEIGHT: f32 = 1.625;
// T3 uses a 0.65rem block margin with 0.875rem chat text.
const BLOCK_SPACING_EM: f32 = 0.65 / 0.875;
const TABLE_CELL_MAX_WIDTH: f32 = 384.0;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::app) struct CodeKey {
    message: Uuid,
    code: u64,
}

pub(super) struct Context<'a, 's> {
    pub(super) colors: Colors,
    pub(super) typography: Typography,
    pub(super) wrap_overrides: &'a HashSet<CodeKey>,
    pub(super) images: &'a media::Images,
    pub(super) selection: &'s super::selection::Document,
    pub(super) workspace: &'a Workspace,
    pub(super) environment_id: Option<Uuid>,
}

pub(super) fn view<'a>(
    items: &'a [markdown::Item],
    message: Uuid,
    ctx: Context<'a, '_>,
) -> Element<'a, Message> {
    let Context {
        colors,
        typography,
        wrap_overrides,
        images,
        selection,
        workspace,
        environment_id,
    } = ctx;
    let prose = markdown::Style {
        font: typography.chat_font.font(),
        inline_code_highlight: markdown::Highlight {
            background: colors.text.scale_alpha(0.1).into(),
            border: border::rounded(4),
        },
        inline_code_padding: [0, 2].into(),
        inline_code_color: colors.text,
        inline_code_font: font::mono(),
        code_block_font: font::mono(),
        link_color: colors.accent,
    };
    let size = typography.chat_size();
    let settings = markdown::Settings {
        h1_size: Pixels(size + 7.0),
        h2_size: Pixels(size + 5.0),
        h3_size: Pixels(size + 3.0),
        h4_size: Pixels(size + 1.0),
        h5_size: Pixels(size + 1.0),
        h6_size: Pixels(size + 1.0),
        spacing: Pixels(size * BLOCK_SPACING_EM),
        ..markdown::Settings::with_text_size(Pixels(size), prose)
    };
    let gallery_items = Rc::new(RefCell::new(Vec::new()));
    let view = markdown::view_with(
        items,
        settings,
        &Viewer {
            message,
            colors,
            workspace,
            environment_id,
            selection: selection.clone(),
            wrap_overrides,
            wrap_code: typography.wrap_code,
            images,
            gallery_items: gallery_items.clone(),
            in_table: false,
        },
    );
    if gallery_items.borrow().is_empty() {
        return view;
    }
    let items: Arc<[_]> = gallery_items.take().into();
    view.map(move |msg| match msg {
        Message::InlineImage(index) => Message::Inspect(gallery::Selection {
            items: items.clone(),
            index,
        }),
        other => other,
    })
}

struct Viewer<'a> {
    selection: super::selection::Document,
    gallery_items: Rc<RefCell<Vec<gallery::Item>>>,
    message: Uuid,
    colors: Colors,
    workspace: &'a Workspace,
    environment_id: Option<Uuid>,
    wrap_overrides: &'a HashSet<CodeKey>,
    wrap_code: bool,
    images: &'a media::Images,
    in_table: bool,
}

impl<'a> Viewer<'a> {
    fn links(&self, paragraph: Element<'a, String>, has_links: bool) -> Element<'a, Message> {
        let root = self.images.directory.as_deref().filter(|_| has_links);
        super::link_menu::wrap(
            paragraph,
            root,
            self.message,
            <Self as markdown::Viewer<Message>>::on_link_click,
        )
    }

    fn thread_chip(
        &self,
        uri: String,
        env_id: Option<&str>,
        thread_id: &str,
        fallback: &str,
        size: f32,
    ) -> Element<'a, Message> {
        let cs = self.colors;
        let is_local = env_id.is_none_or(|other| {
            self.environment_id
                .is_none_or(|local| local.to_string() == other)
        });
        let label = if is_local {
            self.workspace
                .threads
                .get(thread_id)
                .map(|thread| thread.title.as_str())
                .filter(|title| !title.trim().is_empty())
                .unwrap_or(fallback)
                .to_owned()
        } else {
            fallback.to_owned()
        };
        let badge_size = (size * 0.68).clamp(8.5, 11.0);
        let badge = container(
            text("ICE")
                .size(badge_size)
                .font(font::semibold())
                .color(cs.accent),
        )
        .padding([1.0, 4.0])
        .style(move |_| container::Style {
            background: Some(cs.accent.scale_alpha(0.14).into()),
            border: border::rounded(4.0),
            ..Default::default()
        });
        let content = row![
            badge,
            text(super::super::sidebar::short(&label, 64))
                .size(size)
                .color(cs.accent)
                .wrapping(Wrapping::None),
        ]
        .spacing(6)
        .align_y(Center);
        Pressable::new(content)
            .focusable(true)
            .padding([3.0, 6.0])
            .style(move |_, status| {
                let bg = match status {
                    iced::widget::button::Status::Hovered
                    | iced::widget::button::Status::Pressed => {
                        Some(cs.accent.scale_alpha(0.12).into())
                    }
                    _ => Some(cs.accent.scale_alpha(0.05).into()),
                };
                iced::widget::button::Style {
                    background: bg,
                    border: border::rounded(6.0),
                    ..Default::default()
                }
            })
            .on_press(Message::OpenLink(uri))
            .into()
    }
}

impl<'a> markdown::Viewer<'a, Message> for Viewer<'a> {
    fn on_link_click(url: markdown::Uri) -> Message {
        if media::image_link(&url) {
            Message::Inspect(gallery::Selection {
                items: Arc::from([gallery::Item {
                    name: media::image_name(&url),
                    source: gallery::Source::Markdown(url),
                }]),
                index: 0,
            })
        } else {
            Message::OpenLink(url)
        }
    }

    fn paragraph(
        &self,
        settings: markdown::Settings,
        text: &markdown::Text,
    ) -> Element<'a, Message> {
        let spans = text.spans(settings.style);
        let mut thread_refs: Vec<(String, Option<String>, String, String)> = Vec::new();
        let mut has_non_thread_text = false;
        for span in spans.iter() {
            if let Some(uri) = span.link.as_deref()
                && let Some((env_id, thread_id)) = ice::environment::parse_thread_reference(uri)
            {
                if !thread_refs.iter().any(|(existing, ..)| existing == uri) {
                    let label = span.text.trim();
                    let fallback = if label.is_empty() {
                        thread_id.clone()
                    } else {
                        label.to_owned()
                    };
                    thread_refs.push((uri.to_owned(), env_id, thread_id, fallback));
                }
            } else if !span.text.trim().is_empty() {
                has_non_thread_text = true;
            }
        }
        if !self.in_table && !thread_refs.is_empty() && !has_non_thread_text {
            let chips = thread_refs.into_iter().map(|(uri, env_id, id, label)| {
                self.thread_chip(uri, env_id.as_deref(), &id, &label, settings.text_size.0)
            });
            return row(chips).spacing(6).wrap().into();
        }
        let has_links = spans.iter().any(|span| span.link.is_some());
        let paragraph = rich_text(spans.clone())
            .size(settings.text_size)
            .line_height(LINE_HEIGHT)
            .wrapping(Wrapping::WordOrGlyph)
            .on_link_click(std::convert::identity);
        let paragraph = self.selection.rich(
            spans,
            settings.text_size,
            LINE_HEIGHT.into(),
            Wrapping::WordOrGlyph,
            self.links(paragraph.into(), has_links),
        );
        if self.in_table {
            container(paragraph).max_width(TABLE_CELL_MAX_WIDTH).into()
        } else if !thread_refs.is_empty() {
            let chips = thread_refs.into_iter().map(|(uri, env_id, id, label)| {
                self.thread_chip(uri, env_id.as_deref(), &id, &label, settings.text_size.0)
            });
            column![paragraph, row(chips).spacing(6).wrap()]
                .spacing(6)
                .into()
        } else {
            paragraph
        }
    }

    fn heading(
        &self,
        mut settings: markdown::Settings,
        level: &'a markdown::HeadingLevel,
        text: &'a markdown::Text,
        index: usize,
    ) -> Element<'a, Message> {
        settings.style.font = font::weight(settings.style.font, iced::font::Weight::Semibold);
        let spans = text.spans(settings.style);
        let has_links = spans.iter().any(|span| span.link.is_some());
        let size = match level {
            markdown::HeadingLevel::H1 => settings.h1_size,
            markdown::HeadingLevel::H2 => settings.h2_size,
            markdown::HeadingLevel::H3 => settings.h3_size,
            markdown::HeadingLevel::H4 => settings.h4_size,
            markdown::HeadingLevel::H5 => settings.h5_size,
            markdown::HeadingLevel::H6 => settings.h6_size,
        };
        let title = rich_text(spans.clone())
            .size(size)
            .on_link_click(std::convert::identity);
        let title = self.selection.rich(
            spans,
            size,
            Default::default(),
            Default::default(),
            self.links(title.into(), has_links),
        );
        container(title)
            .padding(iced::Padding::ZERO.top(if index > 0 {
                settings.text_size.0 / 2.0
            } else {
                0.0
            }))
            .into()
    }

    fn code_block(
        &self,
        _: markdown::Settings,
        language: Option<&'a str>,
        code: &'a str,
        _: &'a [markdown::Text],
    ) -> Element<'a, Message> {
        let mut hasher = DefaultHasher::new();
        code.hash(&mut hasher);
        let key = CodeKey {
            message: self.message,
            code: hasher.finish(),
        };
        let wrap = self.wrap_code ^ self.wrap_overrides.contains(&key);
        let mut parts = language.unwrap_or("").splitn(2, char::is_whitespace);
        let syntax = parts.next().unwrap_or_default();
        let label = parts
            .next()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .unwrap_or(if syntax.is_empty() { "text" } else { syntax });
        let block = code_block(code)
            .title(super::super::sidebar::short(label, 52))
            .language(syntax)
            .size(Size::Sm)
            .wrap(wrap)
            .max_height(420.0)
            .action(style::icon_button(
                lucide::WRAP_TEXT,
                if wrap {
                    i18n::transcript().disable_line_wrap
                } else {
                    i18n::transcript().wrap_lines
                },
                if wrap {
                    ButtonStyle::Selected
                } else {
                    ButtonStyle::Quiet
                },
                Some(Message::WrapCode(key)),
            ))
            .copy_button(
                Message::Copy(code.strip_suffix('\n').unwrap_or(code).to_owned()),
                false,
            );
        container(
            self.selection
                .code(code, shadcn_iced::style::text::XS, block.into()),
        )
        .style(|theme| {
            let tokens = tokens(theme);
            container::Style {
                background: (!tokens.is_dark()).then(|| tokens.palette.card.into()),
                border: border::rounded(tokens.radius_lg()),
                ..Default::default()
            }
        })
        .into()
    }

    fn image(
        &self,
        settings: markdown::Settings,
        url: &'a markdown::Uri,
        title: &'a str,
        alt: &markdown::Text,
    ) -> Element<'a, Message> {
        let spans = alt.spans(settings.style);
        let alt = spans
            .iter()
            .map(|span| span.text.as_ref())
            .collect::<String>();
        let title = if !title.trim().is_empty() {
            title.to_owned()
        } else if !alt.trim().is_empty() {
            alt
        } else {
            media::image_name(url)
        };
        let mut items = self.gallery_items.borrow_mut();
        let inspect = Message::InlineImage(items.len());
        items.push(gallery::Item {
            name: title.clone(),
            source: gallery::Source::Markdown(url.clone()),
        });
        let tt = i18n::transcript();
        let status = match self.images.get(url) {
            Some(media::ImageState::Ready(handle)) => {
                return gallery::thumbnail(media::picture(handle, 560.0, 360.0), inspect);
            }
            Some(media::ImageState::Failed(_)) => tt.image_unavailable,
            _ => tt.loading_image,
        };
        style::control_with(
            row![
                lucide::IMAGE.sized(14),
                iced::widget::text(format!("{title} · {status}")).size(settings.text_size)
            ]
            .align_y(iced::Center)
            .spacing(7),
            ButtonStyle::Quiet,
        )
        .on_press(inspect)
        .into()
    }

    fn table(
        &self,
        settings: markdown::Settings,
        columns: &'a [markdown::Column],
        rows: &'a [markdown::Row],
    ) -> Element<'a, Message> {
        let cell_viewer = Self {
            in_table: true,
            selection: self.selection.clone(),
            gallery_items: self.gallery_items.clone(),
            ..*self
        };
        let cell_settings = markdown::Settings {
            text_size: Pixels(settings.text_size.0 - 1.0),
            ..settings
        };
        markdown::table(&cell_viewer, cell_settings, columns, rows)
    }
}
