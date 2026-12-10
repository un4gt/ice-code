use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

use ice::{orchestration::Workspace, provider::inventory::Skill};
use iced::{
    Center, Color, Element, Event, Fill, Font, Length, Padding, Pixels, Rectangle, Renderer, Theme,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree},
    },
    border,
    widget::{Space, column, container, markdown, rich_text, row, text, text::Wrapping, tooltip},
};
use shadcn_iced::{
    code_block::{Size, code_block},
    font,
    icon::lucide,
    primitive::Pressable,
    tokens,
};
use uuid::Uuid;

use super::super::{
    composer::{format_skill_display_name, skill_pill_palette},
    gallery,
};
use super::{Message, media};
use crate::app::{
    i18n,
    settings::typography::{TextFont, Typography},
    style::{self, ButtonStyle, Colors, Radius, TypeScale},
};

pub(super) const LINE_HEIGHT: f32 = 1.625;
// Use a 0.65rem block margin relative to 0.875rem chat text.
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
    pub(super) prompt_skills: Option<Rc<HashMap<&'a str, &'a Skill>>>,
}

fn merge_adjacent_spans(
    spans: &[text::Span<'static, String>],
) -> Arc<[text::Span<'static, String>]> {
    let mut merged: Vec<text::Span<'static, String>> = Vec::with_capacity(spans.len());
    for span in spans {
        if let Some(previous) = merged.last_mut()
            && previous.link == span.link
            && previous.font == span.font
            && previous.color == span.color
            && previous.size == span.size
            && previous.line_height == span.line_height
            && previous.padding == span.padding
            && previous.highlight == span.highlight
            && previous.underline == span.underline
            && previous.strikethrough == span.strikethrough
        {
            previous.text.to_mut().push_str(&span.text);
        } else {
            merged.push(span.clone());
        }
    }
    Arc::from(merged)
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
        prompt_skills,
    } = ctx;
    let chat_font = if typography.chat_font == TextFont::Default {
        style::ui_font()
    } else {
        typography.chat_font.font()
    };
    let prose = markdown::Style {
        font: chat_font,
        inline_code_highlight: markdown::Highlight {
            background: colors.surface_subtle.into(),
            border: border::rounded(Radius::XS)
                .width(1.0)
                .color(colors.border_subtle),
        },
        inline_code_padding: [1, 5].into(),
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
            chat_font: typography.chat_font.font(),
            workspace,
            environment_id,
            selection: selection.clone(),
            wrap_overrides,
            wrap_code: typography.wrap_code,
            images,
            gallery_items: gallery_items.clone(),
            prompt_skills,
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
    chat_font: Font,
    workspace: &'a Workspace,
    environment_id: Option<Uuid>,
    wrap_overrides: &'a HashSet<CodeKey>,
    wrap_code: bool,
    images: &'a media::Images,
    prompt_skills: Option<Rc<HashMap<&'a str, &'a Skill>>>,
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

    fn skill_chip(&self, skill: &'a Skill, size: f32) -> Element<'a, Message> {
        let label = format_skill_display_name(skill);
        let description = skill
            .description
            .as_deref()
            .or(skill.short_description.as_deref())
            .unwrap_or(skill.name.as_str());
        let chat_font = self.chat_font;
        let pill = container(
            row![
                lucide::BOX.sized(size * 0.84),
                text(label).size(size).font(chat_font),
            ]
            .spacing(4)
            .align_y(Center),
        )
        .padding([2.0, 6.0])
        .style(|theme: &iced::Theme| {
            let dark = theme.extended_palette().is_dark;
            let shell = tokens(theme).palette.secondary;
            let (background, ink) = skill_pill_palette(dark, shell);
            container::Style {
                background: Some(background.into()),
                text_color: Some(ink),
                border: border::rounded(6.0),
                ..Default::default()
            }
        });
        tooltip(
            pill,
            container(text(description).size(12))
                .padding([5, 8])
                .max_width(400)
                .style(ice_ui::tooltip::style),
            tooltip::Position::Top,
        )
        .gap(4)
        .padding(8)
        .snap_within_viewport(true)
        .style(shadcn_iced::popover::style)
        .into()
    }
}

fn is_skill_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
}

fn is_skill_candidate_char(c: char) -> bool {
    is_skill_ident_char(c) || matches!(c, ':' | '.')
}

fn is_plain_prompt_span(span: &text::Span<'static, String>, inline_code_font: Font) -> bool {
    span.link.is_none() && span.highlight.is_none() && span.font != Some(inline_code_font)
}

fn find_next_skill_mention<'a>(
    text: &str,
    skills: &HashMap<&str, &'a Skill>,
) -> Option<(usize, usize, &'a Skill)> {
    let mut search = 0;
    while let Some(offset) = text[search..].find('$') {
        let dollar = search + offset;
        let left_ok = text[..dollar]
            .chars()
            .next_back()
            .is_none_or(|c| !is_skill_ident_char(c));
        if left_ok {
            let after = &text[dollar + 1..];
            let cand_len = after
                .find(|c: char| !is_skill_candidate_char(c))
                .unwrap_or(after.len());
            let candidate = &after[..cand_len];
            let matched = if !candidate.is_empty() {
                skills
                    .get(candidate)
                    .map(|&skill| (skill, candidate.len()))
                    .or_else(|| {
                        let trimmed = candidate.trim_end_matches([':', '.']);
                        (!trimmed.is_empty())
                            .then(|| skills.get(trimmed).map(|&skill| (skill, trimmed.len())))
                            .flatten()
                    })
            } else {
                None
            };
            if let Some((skill, name_len)) = matched {
                let end = dollar + 1 + name_len;
                let right_ok = text[end..]
                    .chars()
                    .next()
                    .is_none_or(|c| !is_skill_ident_char(c));
                if right_ok {
                    return Some((dollar, end, skill));
                }
            }
        }
        search = dollar + 1;
    }
    None
}

pub(super) fn has_skill_mention(text: &str, skills: &HashMap<&str, &Skill>) -> bool {
    find_next_skill_mention(text, skills).is_some()
}

fn extract_leading_skills<'a>(
    spans: &[text::Span<'static, String>],
    skills: &HashMap<&str, &'a Skill>,
    inline_code_font: Font,
) -> (Vec<&'a Skill>, Vec<text::Span<'static, String>>) {
    let mut leading = Vec::new();
    let mut remaining = Vec::new();
    let mut stopped = false;

    for span in spans {
        if stopped {
            remaining.push(span.clone());
            continue;
        }
        if !is_plain_prompt_span(span, inline_code_font) {
            stopped = true;
            remaining.push(span.clone());
            continue;
        }
        let text = span.text.as_ref();
        let mut cursor = 0;
        while cursor < text.len() {
            let ws_end = text[cursor..]
                .find(|c: char| !c.is_whitespace())
                .map_or(text.len(), |offset| cursor + offset);
            if ws_end == text.len() {
                break;
            }
            let word_end = text[ws_end..]
                .find(char::is_whitespace)
                .map_or(text.len(), |offset| ws_end + offset);
            let word = &text[ws_end..word_end];
            if let Some(skill) = word.strip_prefix('$').and_then(|name| skills.get(name)) {
                leading.push(*skill);
                cursor = word_end;
            } else {
                stopped = true;
                let mut rest = span.clone();
                rest.text = text[ws_end..].to_owned().into();
                remaining.push(rest);
                break;
            }
        }
    }

    if leading.is_empty() {
        return (Vec::new(), spans.to_vec());
    }
    (leading, remaining)
}

fn decorate_inline_skills(
    spans: Vec<text::Span<'static, String>>,
    skills: &HashMap<&str, &Skill>,
    style: &markdown::Style,
    colors: Colors,
) -> Arc<[text::Span<'static, String>]> {
    let dark = colors.background.r + colors.background.g + colors.background.b < 1.5;
    let (_, ink) = skill_pill_palette(dark, colors.surface);
    let background: Color = ink.scale_alpha(if dark { 0.18 } else { 0.12 });
    let mut decorated = Vec::with_capacity(spans.len());

    for span in spans {
        if !is_plain_prompt_span(&span, style.inline_code_font) || !span.text.contains('$') {
            decorated.push(span);
            continue;
        }
        let text = span.text.as_ref();
        let mut plain_start = 0;
        let mut matched_any = false;
        while let Some((rel_start, rel_end, skill)) =
            find_next_skill_mention(&text[plain_start..], skills)
        {
            matched_any = true;
            let start = plain_start + rel_start;
            let end = plain_start + rel_end;
            if plain_start < start {
                let mut prefix = span.clone();
                prefix.text = text[plain_start..start].to_owned().into();
                decorated.push(prefix);
            }
            let mut pill = iced::widget::span(format_skill_display_name(skill));
            pill.font = span.font.or(Some(style.font));
            pill.color = Some(ink);
            pill.padding = [1.0, 4.0].into();
            pill.highlight = Some(markdown::Highlight {
                background: background.into(),
                border: border::rounded(6.0),
            });
            decorated.push(pill);
            plain_start = end;
        }
        if !matched_any {
            decorated.push(span);
        } else if plain_start < text.len() {
            let mut suffix = span.clone();
            suffix.text = text[plain_start..].to_owned().into();
            decorated.push(suffix);
        }
    }

    Arc::from(decorated)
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
        let raw_spans = merge_adjacent_spans(&text.spans(settings.style));
        let (leading_skills, spans) = if !self.in_table
            && let Some(skills) = self.prompt_skills.as_deref()
        {
            let (leading, rest) =
                extract_leading_skills(&raw_spans, skills, settings.style.inline_code_font);
            let decorated = decorate_inline_skills(rest, skills, &settings.style, self.colors);
            (leading, decorated)
        } else {
            (Vec::new(), raw_spans)
        };
        if !leading_skills.is_empty() && spans.iter().all(|span| span.text.trim().is_empty()) {
            let chips = leading_skills
                .into_iter()
                .map(|skill| self.skill_chip(skill, settings.text_size.0));
            return row(chips).spacing(6).wrap().into();
        }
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
            let threads: Element<'a, Message> = row(chips).spacing(6).wrap().into();
            return if leading_skills.is_empty() {
                threads
            } else {
                let skills = leading_skills
                    .into_iter()
                    .map(|skill| self.skill_chip(skill, settings.text_size.0));
                column![row(skills).spacing(6).wrap(), threads]
                    .spacing(6)
                    .into()
            };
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
        let body: Element<'a, Message> = if self.in_table {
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
        };
        if leading_skills.is_empty() {
            body
        } else {
            let skills = leading_skills
                .into_iter()
                .map(|skill| self.skill_chip(skill, settings.text_size.0));
            column![row(skills).spacing(6).wrap(), body]
                .spacing(6)
                .into()
        }
    }

    fn heading(
        &self,
        mut settings: markdown::Settings,
        level: &'a markdown::HeadingLevel,
        text: &'a markdown::Text,
        index: usize,
    ) -> Element<'a, Message> {
        let weight = if cfg!(windows) && i18n::current() == i18n::Locale::ZhCn {
            iced::font::Weight::Bold
        } else {
            iced::font::Weight::Semibold
        };
        settings.style.font = font::weight(settings.style.font, weight);
        let spans = merge_adjacent_spans(&text.spans(settings.style));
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
            .language(syntax)
            .size(Size::Sm)
            .wrap(wrap)
            .max_height(420.0);
        let copy_text = code.strip_suffix('\n').unwrap_or(code).to_owned();
        let tt = i18n::transcript();
        let header = row![
            lucide::CODE_2.sized(13).color(self.colors.faint),
            text(super::super::sidebar::short(label, 52))
                .size(TypeScale::CAPTION)
                .font(font::mono())
                .color(self.colors.muted),
            Space::new().width(Fill),
            style::icon_button(
                lucide::WRAP_TEXT,
                if wrap {
                    tt.disable_line_wrap
                } else {
                    tt.wrap_lines
                },
                if wrap {
                    ButtonStyle::Selected
                } else {
                    ButtonStyle::Quiet
                },
                Some(Message::WrapCode(key)),
            ),
            style::icon_button(
                lucide::COPY,
                tt.copy_output,
                ButtonStyle::Quiet,
                Some(Message::Copy(copy_text)),
            ),
        ]
        .align_y(Center)
        .spacing(6)
        .padding([5, 10]);
        let body = container(
            self.selection
                .code(code, shadcn_iced::style::text::XS, block.into()),
        )
        .padding(Padding::new(6.0).top(6.0))
        .width(Fill)
        .style({
            let fill = self.colors.surface_subtle;
            move |_| container::Style {
                background: Some(fill.into()),
                ..Default::default()
            }
        });
        style::bordered_surface(
            column![
                header,
                style::hairline_h(self.colors.border_subtle, 0.0),
                body,
            ]
            .width(Fill),
            self.colors.surface,
            self.colors.border_subtle,
            Radius::LG,
        )
        .clip(true)
        .width(Fill)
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
            prompt_skills: None,
            ..*self
        };
        let cell_spacing = (settings.text_size.0 * 1.15).max(14.0);
        let cell_size = (settings.text_size.0 - 0.5).max(10.0);
        let cell_settings = markdown::Settings {
            text_size: Pixels(cell_size),
            spacing: Pixels(cell_spacing),
            ..settings
        };
        let header_height = (cell_size * LINE_HEIGHT + cell_spacing).round();
        let table = Element::new(TableHeaderBackdrop {
            content: markdown::table(&cell_viewer, cell_settings, columns, rows),
            header_height,
            fill: self.colors.surface_subtle,
            divider: self.colors.border_subtle,
        });
        style::bordered_surface(
            table,
            self.colors.surface,
            self.colors.border_subtle,
            Radius::LG,
        )
        .clip(true)
        .width(Fill)
        .into()
    }
}

struct TableHeaderBackdrop<'a> {
    content: Element<'a, Message>,
    header_height: f32,
    fill: Color,
    divider: Color,
}

impl Widget<Message, Theme, Renderer> for TableHeaderBackdrop<'_> {
    fn size(&self) -> iced::Size<Length> {
        iced::Size::new(Fill, self.content.as_widget().size().height)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let child_node = if let Some(child_tree) = tree.children.first_mut() {
            self.content
                .as_widget_mut()
                .layout(child_tree, renderer, limits)
        } else {
            layout::Node::new(limits.min())
        };
        let size = limits.resolve(Fill, Length::Shrink, child_node.size());
        layout::Node::with_children(size, vec![child_node])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if let Some((child_tree, child_layout)) =
            tree.children.first_mut().zip(layout.children().next())
        {
            self.content
                .as_widget_mut()
                .operate(child_tree, child_layout, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Some((child_tree, child_layout)) =
            tree.children.first_mut().zip(layout.children().next())
        {
            self.content.as_widget_mut().update(
                child_tree,
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        tree.children.first().zip(layout.children().next()).map_or(
            mouse::Interaction::None,
            |(child_tree, child_layout)| {
                self.content.as_widget().mouse_interaction(
                    child_tree,
                    child_layout,
                    cursor,
                    viewport,
                    renderer,
                )
            },
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let (child_tree, child_layout) = tree.children.first_mut().zip(layout.children().next())?;
        self.content.as_widget_mut().overlay(
            child_tree,
            child_layout,
            renderer,
            viewport,
            translation,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if bounds.intersects(viewport) {
            let header_h = self.header_height.min(bounds.height);
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: bounds.x,
                        y: bounds.y,
                        width: bounds.width,
                        height: header_h,
                    },
                    ..renderer::Quad::default()
                },
                self.fill,
            );
            if bounds.height > header_h {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x: bounds.x,
                            y: bounds.y + header_h,
                            width: bounds.width,
                            height: 1.0,
                        },
                        ..renderer::Quad::default()
                    },
                    self.divider,
                );
            }
        }
        if let Some((child_tree, child_layout)) =
            tree.children.first().zip(layout.children().next())
        {
            self.content.as_widget().draw(
                child_tree,
                renderer,
                theme,
                style,
                child_layout,
                cursor,
                viewport,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::style::Appearance;

    fn test_skill(name: &str, display_name: Option<&str>) -> Result<Skill, serde_json::Error> {
        serde_json::from_value(serde_json::json!({
            "name": name,
            "displayName": display_name,
            "enabled": true,
            "path": format!("skills/{name}"),
            "scope": "system",
            "description": format!("Instructions for {name}")
        }))
    }

    fn prose_style() -> markdown::Style {
        let colors = Appearance::Light.colors();
        markdown::Style {
            font: Font::DEFAULT,
            inline_code_highlight: markdown::Highlight {
                background: colors.text.scale_alpha(0.1).into(),
                border: border::rounded(4),
            },
            inline_code_padding: [0, 2].into(),
            inline_code_color: colors.text,
            inline_code_font: font::mono(),
            code_block_font: font::mono(),
            link_color: colors.accent,
        }
    }

    #[test]
    fn leading_and_inline_skills_are_preserved_in_user_prompts_while_ignoring_amounts_and_code()
    -> Result<(), Box<dyn std::error::Error>> {
        let s1 = test_skill("sys-doc", Some("System Documentation Extended"))?;
        let s2 = test_skill("git-commit", None)?;
        let skills: HashMap<&str, &Skill> = [("sys-doc", &s1), ("git-commit", &s2)]
            .into_iter()
            .collect();
        let style = prose_style();

        // Leading skill + prompt text.
        let spans = vec![iced::widget::span("$sys-doc 帮我整理接口文档，预算 $20")];
        let (leading, rest) = extract_leading_skills(&spans, &skills, style.inline_code_font);
        assert_eq!(leading.len(), 1);
        assert_eq!(leading[0].name, "sys-doc");
        let decorated = decorate_inline_skills(rest, &skills, &style, Appearance::Light.colors());
        assert_eq!(decorated.len(), 1);
        assert_eq!(decorated[0].text.as_ref(), "帮我整理接口文档，预算 $20");
        assert!(decorated[0].highlight.is_none());

        // Mid-sentence skill with trailing Chinese punctuation + inline code ignored.
        let mut code_span = iced::widget::span("$git-commit");
        code_span.font = Some(style.inline_code_font);
        code_span.highlight = Some(style.inline_code_highlight);
        let spans = vec![
            iced::widget::span("先用 $git-commit，再对比 "),
            code_span,
            iced::widget::span(" 和 $20"),
        ];
        let (leading, rest) = extract_leading_skills(&spans, &skills, style.inline_code_font);
        assert!(leading.is_empty());
        let decorated = decorate_inline_skills(rest, &skills, &style, Appearance::Light.colors());
        assert_eq!(decorated[0].text.as_ref(), "先用 ");
        assert_eq!(decorated[1].text.as_ref(), "Git Commit");
        assert!(decorated[1].highlight.is_some());
        assert_eq!(decorated[2].text.as_ref(), "，再对比 ");
        assert_eq!(decorated[3].text.as_ref(), "$git-commit");
        assert_eq!(decorated[3].font, Some(style.inline_code_font));
        assert_eq!(decorated[4].text.as_ref(), " 和 $20");

        // Adjacent identifier characters must not trigger partial skill matches.
        let spans = vec![iced::widget::span(
            "忽略 foo$git-commit 和 $git-commit-extra",
        )];
        let decorated = decorate_inline_skills(spans, &skills, &style, Appearance::Light.colors());
        assert_eq!(decorated.len(), 1);
        assert_eq!(
            decorated[0].text.as_ref(),
            "忽略 foo$git-commit 和 $git-commit-extra"
        );
        assert!(decorated[0].highlight.is_none());
        Ok(())
    }
}
