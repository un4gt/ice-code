use ice_desktop_client::typography::{TextFont, Typography};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

use ice::{orchestration::Workspace, provider::inventory::Skill};
use ice_ui::Element;
use iced::{
    Center, Color, Fill, Font, Pixels, border,
    widget::{Space, column, container, markdown, rich_text, row, text, text::Wrapping, tooltip},
};
use linkify::{LinkFinder, LinkKind};
use shadcn_iced::{font, icon::lucide, primitive::Pressable, tokens};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
use uuid::Uuid;

use super::{Message, math, media, mermaid};

mod formulas;
use crate::gallery;
use crate::{
    i18n,
    style::{self, ButtonStyle, Colors, Radius},
};
use ice_desktop_client::skills::{format_skill_display_name, skill_pill_palette};

pub(super) const LINE_HEIGHT: f32 = 1.625;
// Use a 0.65rem block margin relative to 0.875rem chat text.
const BLOCK_SPACING_EM: f32 = 0.65 / 0.875;
const INLINE_CODE_SCALE: f32 = 0.85;
const TABLE_CELL_MAX_WIDTH: f32 = 384.0;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CodeKey {
    message: Uuid,
    code: u64,
}

pub(super) struct Context<'a, 's> {
    pub(super) colors: Colors,
    pub(super) typography: Typography,
    pub(super) wrap_overrides: &'a HashSet<CodeKey>,
    pub(super) images: &'a media::Images,
    pub(super) formulas: &'a [math::Formula],
    pub(super) streaming_source: Option<&'a str>,
    pub(super) tables: super::table::Controls<'a>,
    pub(super) selection: &'s super::selection::Document,
    pub(super) workspace: &'a Workspace,
    pub(super) environment_id: Option<Uuid>,
    /// Present for user prompts, including when no skills are installed.
    pub(super) prompt_skills: Option<Rc<HashMap<&'a str, &'a Skill>>>,
}

fn refine_and_merge_spans(
    spans: &[text::Span<'static, String>],
    text_size: f32,
    style: &markdown::Style,
    strong_font: Font,
    soften_strong: bool,
) -> Arc<[text::Span<'static, String>]> {
    let inline_code_size = Pixels((text_size * INLINE_CODE_SCALE).max(10.0));
    let mut merged: Vec<text::Span<'static, String>> = Vec::with_capacity(spans.len());
    for raw in spans {
        let mut span = raw.clone();
        if span.highlight.is_some() && span.font == Some(style.inline_code_font) {
            span.size = Some(inline_code_size);
            // Match the inline code box in Web, including its 1px border.
            span.padding = [inline_code_size.0 * 0.1, inline_code_size.0 * 0.35 + 1.0].into();
            if span.link.is_none() && inline_web_url(&span.text) {
                span.link = Some(span.text.to_string());
                span.color = Some(style.link_color);
            }
        } else if soften_strong
            && let Some(mut span_font) = span.font
            && span_font.weight == iced::font::Weight::Bold
        {
            span_font.family = strong_font.family;
            span_font.weight = strong_font.weight;
            span.font = Some(span_font);
        }

        if let Some(previous) = merged.last_mut()
            && previous.link == span.link
            && previous.font == span.font
            && previous.color == span.color
            && previous.size == span.size
            && previous.line_height == span.line_height
            && previous.padding == span.padding
            && previous.highlight.is_none()
            && span.highlight.is_none()
            && previous.underline == span.underline
            && previous.strikethrough == span.strikethrough
        {
            previous.text.to_mut().push_str(&span.text);
        } else {
            merged.push(span);
        }
    }
    // Markdown can split a URL at punctuation. Detect links after merging
    // same-style text, before the CJK fallback splits it by script.
    let merged = link_plain_web_urls(merged, style.link_color);
    if !merged.iter().any(needs_upright_fallback) {
        return Arc::from(merged);
    }
    let mut result = Vec::with_capacity(merged.len());
    for mut span in merged {
        if !needs_upright_fallback(&span) {
            result.push(span);
            continue;
        }
        // cosmic-text limits fallback to faces of the requested style. Most
        // CJK fonts have no italic face. Keep Latin emphasis and font weight.
        let text = std::mem::take(&mut span.text);
        let mut start = 0;
        let mut upright = true;
        let mut push_run = |value: &str, upright: bool| {
            let mut run = span.clone();
            run.text = value.to_owned().into();
            if upright && let Some(font) = &mut run.font {
                font.style = iced::font::Style::Normal;
            }
            result.push(run);
        };
        // A link must remain one hover target even with a mixed-script label.
        if span.link.is_none() {
            for (offset, grapheme) in text.grapheme_indices(true) {
                let wide = grapheme.width() == 2;
                if offset > 0 && wide != upright {
                    push_run(&text[start..offset], upright);
                    start = offset;
                }
                upright = wide;
            }
        }
        push_run(&text[start..], upright);
    }
    Arc::from(result)
}

fn link_plain_web_urls(
    spans: Vec<text::Span<'static, String>>,
    color: Color,
) -> Vec<text::Span<'static, String>> {
    let candidate = |span: &text::Span<'_, String>| {
        span.link.is_none() && span.highlight.is_none() && span.text.contains("://")
    };
    if !spans.iter().any(candidate) {
        return spans;
    }

    let mut finder = LinkFinder::new();
    finder.kinds(&[LinkKind::Url]);
    let mut result = Vec::with_capacity(spans.len() + 2);
    for mut span in spans {
        if !candidate(&span) {
            result.push(span);
            continue;
        }
        let text = std::mem::take(&mut span.text);
        let fragment = |value: &str| {
            let mut piece = span.clone();
            piece.text = value.to_owned().into();
            piece
        };
        // Linkify accepts Unicode paths, including adjacent CJK punctuation.
        // Bound the search without stripping punctuation from the visible text.
        let delimiter = |c: char| "。，、；：！？【】《》「」『』“”‘’".contains(c);
        let mut offset = 0;
        let mut copied = 0;
        for part in text.split_inclusive(delimiter) {
            let next_part = offset + part.len();
            let mut rest = part.trim_end_matches(delimiter);
            while let Some(link) = finder.links(rest).next() {
                let start = offset + link.start();
                let url = trim_fullwidth_parentheses(link.as_str());
                // Linkify can consume adjacent links in separate CJK parentheses.
                // Resume at the boundary we used, not at the end of its match.
                let consumed = link.start() + url.len();
                rest = &rest[consumed..];
                offset += consumed;
                if !inline_web_url(url) {
                    continue;
                }
                if copied < start {
                    result.push(fragment(&text[copied..start]));
                }
                result.push(fragment(url).link(url.to_owned()).color(color));
                copied = offset;
            }
            offset = next_part;
        }
        if copied < text.len() {
            result.push(fragment(&text[copied..]));
        }
    }
    result
}

// A closing parenthesis can belong to the surrounding sentence. Keep paired
// parentheses in a path, including nested pairs, without changing the label.
fn trim_fullwidth_parentheses(url: &str) -> &str {
    let Some((_, address)) = url.split_once("://") else {
        return url;
    };
    let host_end = address
        .find(['/', '?', '#'])
        .map_or(url.len(), |index| url.len() - address.len() + index);
    let mut depth = 0;
    let mut open = 0;
    for (index, ch) in url.match_indices(['（', '）']) {
        if ch == "（" {
            if depth == 0 {
                if index < host_end {
                    return &url[..index];
                }
                open = index;
            }
            depth += 1;
        } else if depth == 0 {
            return &url[..index];
        } else {
            depth -= 1;
        }
    }
    if depth == 0 { url } else { &url[..open] }
}

fn inline_web_url(value: &str) -> bool {
    // URL parsing alone also accepts shorthand like http:example and escapes
    // spaces in command arguments. Only link a complete, standalone address.
    let Some((scheme, address)) = value.split_once("://") else {
        return false;
    };
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !address.starts_with('/')
        && !address.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\')
        && media::remote_url(value).is_some()
}

fn needs_upright_fallback(span: &text::Span<'_, String>) -> bool {
    span.font
        .is_some_and(|font| font.style == iced::font::Style::Italic)
        && span.text.graphemes(true).any(|g| g.width() == 2)
}

fn display_spans(spans: &Arc<[text::Span<'static, String>]>) -> Arc<[text::Span<'static, String>]> {
    if !spans.last().is_some_and(|span| span.link.is_some()) {
        return spans.clone();
    }
    // Iced 0.14 hit_span rejects the end-of-line cursor before applying its
    // affinity. A zero-width word joiner keeps the last glyph's right half
    // clickable. Selection and copy still use the original spans.
    let mut display = spans.to_vec();
    display.push(iced::widget::span("\u{2060}"));
    display.into()
}

pub(super) fn view<'a>(
    items: &'a [markdown::Item],
    message: Uuid,
    ctx: Context<'a, '_>,
) -> Element<'a, Message> {
    let gallery = Rc::new(MessageGallery::default());
    let body = block(items, message, ctx, &gallery);
    gallery.wrap(body)
}

// A reply can have several Markdown blocks separated by charts. Collect the
// targets in display order without fetching linked images while laying out text.
#[derive(Default)]
pub(super) struct MessageGallery {
    items: RefCell<Vec<gallery::Item>>,
    links: RefCell<HashMap<String, usize>>,
}

impl MessageGallery {
    fn add(&self, item: gallery::Item) -> usize {
        let mut items = self.items.borrow_mut();
        let index = items.len();
        items.push(item);
        index
    }

    fn register_link(&self, url: &str) {
        let mut links = self.links.borrow_mut();
        if links.contains_key(url) || !media::image_link(url) {
            return;
        }
        let index = self.add(gallery::Item {
            name: media::image_name(url),
            source: gallery::Source::Markdown(url.to_owned()),
        });
        links.insert(url.to_owned(), index);
    }

    pub(super) fn wrap<'a>(&self, view: Element<'a, Message>) -> Element<'a, Message> {
        let items = self.items.take();
        if items.is_empty() {
            return view;
        }
        let items: Arc<[_]> = items.into();
        let links = self.links.take();
        view.map(move |msg| {
            let index = match msg {
                Message::InlineImage(index) => index,
                Message::OpenLink(ref url) => match links.get(url) {
                    Some(&index) => index,
                    None => return msg,
                },
                other => return other,
            };
            Message::Inspect(gallery::Selection {
                items: items.clone(),
                index,
            })
        })
    }
}

pub(super) fn block<'a>(
    items: &'a [markdown::Item],
    message: Uuid,
    ctx: Context<'a, '_>,
    gallery: &Rc<MessageGallery>,
) -> Element<'a, Message> {
    let Context {
        colors,
        typography,
        wrap_overrides,
        images,
        formulas,
        streaming_source,
        tables,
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
    let strong_font = if typography.chat_font == TextFont::Default {
        style::ui_font_semibold()
    } else {
        font::weight(typography.chat_font.font(), iced::font::Weight::Semibold)
    };
    let prose = markdown::Style {
        font: chat_font,
        inline_code_highlight: markdown::Highlight {
            background: colors.inline_code_background.into(),
            border: border::rounded(Radius::XS),
        },
        inline_code_padding: iced::Padding::ZERO,
        inline_code_color: colors.inline_code_foreground,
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
    let viewer = Viewer {
        message,
        colors,
        chat_font,
        strong_font,
        workspace,
        environment_id,
        selection: selection.clone(),
        wrap_overrides,
        wrap_code: typography.wrap_code,
        render_math: typography.render_math,
        formulas,
        images,
        streaming_source,
        tables,
        gallery: gallery.clone(),
        prompt: prompt_skills.map(|skills| Prompt {
            skills,
            threads: RefCell::default(),
        }),
        in_table: false,
    };
    if let Some(prompt) = &viewer.prompt {
        // Collect references across paragraphs before placing the first block.
        let blocks: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(index, item)| markdown::item(&viewer, settings, item, index))
            .filter(|block| !block.as_widget().size_hint().is_void())
            .collect();
        let threads = prompt.threads.take();
        if threads.is_empty() {
            column(blocks).spacing(settings.spacing).into()
        } else {
            let chips = row(threads.into_iter().map(|(_, chip)| chip))
                .spacing(6)
                .wrap();
            if blocks.is_empty() {
                chips.into()
            } else {
                let body = column(blocks).spacing(settings.spacing);
                column![chips, body].spacing(6).into()
            }
        }
    } else {
        markdown::view_with(items, settings, &viewer)
    }
}

struct Prompt<'a> {
    skills: Rc<HashMap<&'a str, &'a Skill>>,
    threads: RefCell<Vec<(String, Element<'a, Message>)>>,
}

struct Viewer<'a> {
    selection: super::selection::Document,
    gallery: Rc<MessageGallery>,
    message: Uuid,
    colors: Colors,
    chat_font: Font,
    strong_font: Font,
    workspace: &'a Workspace,
    environment_id: Option<Uuid>,
    wrap_overrides: &'a HashSet<CodeKey>,
    wrap_code: bool,
    render_math: bool,
    formulas: &'a [math::Formula],
    images: &'a media::Images,
    streaming_source: Option<&'a str>,
    tables: super::table::Controls<'a>,
    prompt: Option<Prompt<'a>>,
    in_table: bool,
}

impl<'a> Viewer<'a> {
    fn diagram(&self, key: mermaid::Key, code: &'a str, label: &str) -> Element<'a, Message> {
        if let Some(mermaid::State::Ready(handle)) = self.images.diagrams.get(key) {
            let index = self.gallery.add(gallery::Item {
                name: label.to_owned(),
                source: gallery::Source::Diagram(handle.clone()),
            });
            return container(gallery::thumbnail(
                media::picture(handle, 560.0, 360.0),
                Message::InlineImage(index),
            ))
            .center_x(Fill)
            .into();
        }
        iced::widget::sensor(
            container(text(i18n::transcript().loading_visualization).color(self.colors.muted))
                .center_x(Fill)
                .center_y(100),
        )
        .key(key)
        .anticipate(80.0)
        .on_show(move |_| Message::LoadDiagram(key, code.to_owned()))
        .into()
    }

    fn links(
        &self,
        paragraph: Element<'a, String>,
        spans: &[text::Span<'_, String>],
    ) -> Element<'a, Message> {
        let mut links = spans
            .iter()
            .filter_map(|span| span.link.as_deref())
            .peekable();
        if links.peek().is_none() {
            return paragraph.map(Message::OpenLink);
        }
        let remote = self.images.remote_thread();
        for url in links {
            if remote.is_some() && url.starts_with("sandbox:/mnt/data/") {
                continue;
            }
            self.gallery.register_link(url);
        }
        super::link_menu::wrap(
            paragraph,
            self.images.directory.as_deref(),
            remote,
            self.message,
            Message::OpenLink,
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
            text(ice_desktop_client::short(&label, 64))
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

    fn reference_card(
        &self,
        reference: ice::prompt_context::Reference,
        uri: &str,
        size: f32,
    ) -> Element<'a, Message> {
        let cs = self.colors;
        let reply = matches!(reference, ice::prompt_context::Reference::Reply(_));
        let title = if reply {
            i18n::composer().quote
        } else {
            reference.label()
        };
        let mut content = column![
            row![
                lucide::QUOTE.sized(size * 0.82).color(cs.accent),
                text(title.to_owned())
                    .font(font::semibold())
                    .size(size * 0.9)
                    .color(cs.accent)
            ]
            .spacing(5)
            .align_y(Center),
            text(ice_desktop_client::short(reference.excerpt(), 240))
                .font(self.chat_font)
                .size(size * 0.92)
                .color(cs.muted),
        ]
        .spacing(4);
        if let Some(comment) = reference.comment().filter(|text| !text.is_empty()) {
            content = content.push(text(comment.to_owned()).font(self.chat_font).size(size));
        }
        let card = style::surface(content, cs.accent.scale_alpha(0.06), 8.0).padding([6, 9]);
        if reply {
            Pressable::new(card)
                .focusable(true)
                .padding(0)
                .on_press(Message::OpenLink(uri.to_owned()))
                .into()
        } else {
            card.into()
        }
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

fn prompt_without_thread_links(
    spans: &[text::Span<'static, String>],
    thread_uris: &HashSet<&str>,
) -> Arc<[text::Span<'static, String>]> {
    let mut body: Vec<text::Span<'static, String>> = Vec::with_capacity(spans.len());
    let mut after_link = false;
    for span in spans {
        if span
            .link
            .as_deref()
            .is_some_and(|uri| thread_uris.contains(uri))
        {
            after_link = true;
            continue;
        }
        let mut span = span.clone();
        // The composer separates a dropped reference from its neighbours with spaces.
        if after_link && span.link.is_none() && span.highlight.is_none() {
            let trimmed = match body.last() {
                None => span.text.trim_start(),
                Some(previous) if previous.text.ends_with(char::is_whitespace) => {
                    span.text.trim_start_matches(' ')
                }
                _ => span.text.as_ref(),
            };
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.len() != span.text.len() {
                span.text = trimmed.to_owned().into();
            }
        }
        after_link = false;
        body.push(span);
    }
    if after_link
        && let Some(last) = body.last_mut()
        && last.link.is_none()
        && last.highlight.is_none()
    {
        last.text = last.text.trim_end().to_owned().into();
    }
    Arc::from(body)
}

impl<'a> markdown::Viewer<'a, Message> for Viewer<'a> {
    fn on_link_click(url: markdown::Uri) -> Message {
        Message::OpenLink(url)
    }

    fn paragraph(
        &self,
        settings: markdown::Settings,
        text: &markdown::Text,
    ) -> Element<'a, Message> {
        let raw_spans = refine_and_merge_spans(
            &text.spans(settings.style),
            settings.text_size.0,
            &settings.style,
            self.strong_font,
            true,
        );
        let (leading_skills, spans) = if let Some(prompt) = &self.prompt
            && !prompt.skills.is_empty()
        {
            let skills = &prompt.skills;
            let (leading, rest) =
                extract_leading_skills(&raw_spans, skills, settings.style.inline_code_font);
            let decorated = decorate_inline_skills(rest, skills, &settings.style, self.colors);
            (leading, decorated)
        } else {
            (Vec::new(), raw_spans)
        };
        if self.in_table {
            return container(self.paragraph_content(spans, settings.text_size))
                .max_width(TABLE_CELL_MAX_WIDTH)
                .into();
        }
        let mut thread_uris = HashSet::new();
        let mut chips = Vec::new();
        let mut has_non_thread_text = false;
        for span in spans.iter() {
            if let Some(prompt) = &self.prompt
                && let Some(uri) = span.link.as_deref()
                && let Some(reference) = ice::prompt_context::Reference::parse(uri)
            {
                if thread_uris.insert(uri) {
                    prompt.threads.borrow_mut().push((
                        uri.to_owned(),
                        self.reference_card(reference, uri, settings.text_size.0),
                    ));
                }
                continue;
            }
            if let Some(uri) = span.link.as_deref()
                && let Some((env_id, thread_id)) = ice::environment::parse_thread_reference(uri)
            {
                if thread_uris.insert(uri) {
                    let label = span.text.trim();
                    let chip = self.thread_chip(
                        uri.to_owned(),
                        env_id.as_deref(),
                        &thread_id,
                        if label.is_empty() { &thread_id } else { label },
                        settings.text_size.0,
                    );
                    if let Some(prompt) = &self.prompt {
                        let mut threads = prompt.threads.borrow_mut();
                        if !threads.iter().any(|(existing, _)| existing == uri) {
                            threads.push((uri.to_owned(), chip));
                        }
                    } else {
                        chips.push(chip);
                    }
                }
            } else if !span.text.trim().is_empty() {
                has_non_thread_text = true;
            }
        }
        let body: Element<'a, Message> = if !has_non_thread_text && chips.is_empty() {
            Space::new().height(0).into()
        } else if thread_uris.is_empty() {
            self.paragraph_content(spans, settings.text_size)
        } else if self.prompt.is_some() {
            let spans = prompt_without_thread_links(&spans, &thread_uris);
            self.paragraph_content(spans, settings.text_size)
        } else if !has_non_thread_text {
            row(chips).spacing(6).wrap().into()
        } else {
            let paragraph = self.paragraph_content(spans, settings.text_size);
            column![paragraph, row(chips).spacing(6).wrap()]
                .spacing(6)
                .into()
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
        settings.style.font = self.strong_font;
        let size = match level {
            markdown::HeadingLevel::H1 => settings.h1_size,
            markdown::HeadingLevel::H2 => settings.h2_size,
            markdown::HeadingLevel::H3 => settings.h3_size,
            markdown::HeadingLevel::H4 => settings.h4_size,
            markdown::HeadingLevel::H5 => settings.h5_size,
            markdown::HeadingLevel::H6 => settings.h6_size,
        };
        let spans = refine_and_merge_spans(
            &text.spans(settings.style),
            size.0,
            &settings.style,
            self.strong_font,
            false,
        );
        let title = if self.contains_math(&spans) || spans.iter().any(|s| s.highlight.is_some()) {
            self.paragraph_content(spans, size)
        } else {
            let title = rich_text(display_spans(&spans))
                .size(size)
                .on_link_click(std::convert::identity);
            let title = self.links(title.into(), &spans);
            self.selection
                .rich(spans, size, Default::default(), Default::default(), title)
        };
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
        let code_hash = hasher.finish();
        let key = CodeKey {
            message: self.message,
            code: code_hash,
        };
        let wrap = self.wrap_code ^ self.wrap_overrides.contains(&key);
        let mut parts = language.unwrap_or("").splitn(2, char::is_whitespace);
        let syntax = parts.next().unwrap_or_default();
        let label = parts
            .next()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .unwrap_or(if syntax.is_empty() { "text" } else { syntax });
        let diagram = mermaid::Key {
            code: code_hash,
            dark: self.colors.dark,
        };
        // Iced also emits the unfinished fence at the end of a streaming reply.
        let unfinished = self
            .streaming_source
            .is_some_and(|source| source.trim_end().ends_with(code.trim_end()));
        let is_diagram = !unfinished
            && (syntax.eq_ignore_ascii_case("mermaid") || syntax.eq_ignore_ascii_case("mmd"))
            && !code.trim().is_empty();
        let failed = is_diagram
            && (code.len() > mermaid::MAX_SOURCE_BYTES
                || matches!(
                    self.images.diagrams.get(diagram),
                    Some(mermaid::State::Failed)
                ));
        let can_preview = is_diagram && !failed;
        let preview = can_preview && !self.images.diagrams.shows_source(&key);
        let copy_text = code.strip_suffix('\n').unwrap_or(code).to_owned();
        let tt = i18n::transcript();
        let header_ink = self.colors.code_foreground.scale_alpha(0.72);
        let header = row![
            lucide::CODE_2.sized(13).color(header_ink),
            text(ice_desktop_client::short(label, 52))
                .size(style::text_xs())
                .font(font::mono())
                .color(header_ink),
            Space::new().width(Fill),
            can_preview.then(|| style::icon_button(
                if preview {
                    lucide::CODE_2
                } else {
                    lucide::IMAGE
                },
                if preview {
                    tt.show_source
                } else {
                    tt.show_diagram
                },
                ButtonStyle::Quiet,
                Some(Message::ToggleDiagram(key.clone())),
            )),
            (!preview).then(|| style::icon_button(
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
            )),
            style::icon_button(
                lucide::COPY,
                tt.copy_output,
                ButtonStyle::Quiet,
                Some(Message::Copy(copy_text)),
            ),
        ]
        .align_y(Center)
        .spacing(6)
        .padding([6, 12]);
        let body = if preview {
            container(self.diagram(diagram, code, label))
                .padding([4, 10])
                .width(Fill)
                .into()
        } else {
            let block = self.tables.code_id(self.message);
            let window = self.images.windows.get(&block).cloned().unwrap_or_default();
            let source_window = super::code::SourceWindow { block, window };
            let highlighted = if unfinished {
                None
            } else {
                self.images.highlights.view(
                    code.trim_end_matches('\n'),
                    syntax,
                    code_hash,
                    self.colors,
                    wrap,
                    &self.selection,
                    &source_window,
                )
            };
            let source = highlighted.unwrap_or_else(|| {
                super::code::plain_view(
                    code,
                    wrap,
                    self.colors.code_foreground,
                    &self.selection,
                    &source_window,
                )
            });
            if failed {
                column![
                    container(
                        text(tt.diagram_unavailable)
                            .size(style::text_xs())
                            .color(self.colors.muted),
                    )
                    .padding([6, 12]),
                    source,
                ]
                .spacing(2)
                .into()
            } else {
                source
            }
        };
        style::bordered_surface(
            column![
                header,
                style::hairline_h(self.colors.code_border.scale_alpha(0.45), 0.0),
                body
            ]
            .width(Fill),
            self.colors.code_background,
            self.colors.code_border,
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
        let index = self.gallery.add(gallery::Item {
            name: title.clone(),
            source: gallery::Source::Markdown(url.clone()),
        });
        let inspect = Message::InlineImage(index);
        let tt = i18n::transcript();
        let status = match self.images.get(url) {
            Some(media::ImageState::Ready(preview)) => {
                return gallery::thumbnail(media::picture(&preview.handle, 560.0, 360.0), inspect);
            }
            Some(media::ImageState::Deferred) => tt.load_external_image,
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
            gallery: self.gallery.clone(),
            tables: self.tables.clone(),
            selection: self.selection.clone(),
            prompt: None,
            ..*self
        };
        let cell_spacing = (settings.text_size.0 * 1.15).max(14.0);
        let cell_size = (settings.text_size.0 - 0.5).max(10.0);
        let cell_settings = markdown::Settings {
            text_size: Pixels(cell_size),
            spacing: Pixels(cell_spacing),
            ..settings
        };
        let table = self
            .tables
            .long_table(
                self.message,
                rows.len(),
                cell_size,
                self.chat_font,
                self.colors,
                &self.selection,
                self.images,
            )
            .unwrap_or_else(|| markdown::table(&cell_viewer, cell_settings, columns, rows));
        let body = container(table).padding([4, 0]).width(Fill);
        self.tables.wrap(body.into(), self.message, self.colors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Appearance;

    #[tokio::test]
    async fn image_links_open_the_clicked_picture_in_message_order()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice_ui::test_interface::Interface;
        use iced::{Event, Point, Size, mouse};

        let source = "[Compare](compare.png) · [Wide](wide.png) · [Tall](tall.png)\n\n\
                      [Wide again](wide.png) · [Notes](notes.md)";
        let document = markdown::Content::parse(source);
        let images = media::Images::default();
        let workspace = Workspace::default();
        let code = HashSet::new();
        let view = || {
            super::view(
                document.items(),
                Uuid::nil(),
                Context {
                    colors: Appearance::Light.colors(),
                    typography: Default::default(),
                    wrap_overrides: &code,
                    images: &images,
                    selection: &Default::default(),
                    workspace: &workspace,
                    environment_id: None,
                    prompt_skills: None,
                    formulas: &[],
                    streaming_source: None,
                    tables: Default::default(),
                },
            )
        };
        let mut ui = Interface::new(Size::new(600.0, 200.0)).await?;
        let mut click = |point: Point| {
            ui.prepare(
                view(),
                Some((
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    point,
                )),
            );
            ui.prepare(
                view(),
                Some((
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                    point,
                )),
            )
            .1
        };
        let messages = click(Point::new(6.0, 8.0));
        let [Message::Inspect(first)] = messages.as_slice() else {
            return Err("image link did not open the gallery".into());
        };
        assert_eq!(first.index, 0);
        assert_eq!(
            first
                .items
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["compare.png", "wide.png", "tall.png"]
        );
        let messages = click(Point::new(6.0, 44.0));
        let [Message::Inspect(second)] = messages.as_slice() else {
            return Err("second paragraph did not open the gallery".into());
        };
        assert_eq!(second.index, 1);
        let mut selection = second.clone();
        selection.step(true);
        assert_eq!(
            selection.current().map(|item| item.name.as_str()),
            Some("tall.png")
        );
        selection.step(false);
        assert_eq!(selection.index, 1);
        Ok(())
    }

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
    fn plain_web_addresses_are_links_without_changing_the_surrounding_text() {
        let style = prose_style();
        for (source, expected) in [
            ("👉 http://127.0.0.1:4321/", vec!["http://127.0.0.1:4321/"]),
            ("https://example.org（示例）", vec!["https://example.org"]),
            (
                "（https://example.org/a）（https://example.org/b）",
                vec!["https://example.org/a", "https://example.org/b"],
            ),
            (
                "见（https://example.org/图（旧）.html），另见 https://example.org/图（新版）。",
                vec![
                    "https://example.org/图（旧）.html",
                    "https://example.org/图（新版）",
                ],
            ),
            (
                "访问（http://localhost:3000/），或 https://example.org/文档?a=1&b=2#标题。接着看",
                vec![
                    "http://localhost:3000/",
                    "https://example.org/文档?a=1&b=2#标题",
                ],
            ),
            (
                "(https://example.org/a_(b)) and http://[::1]:4321/.",
                vec!["https://example.org/a_(b)", "http://[::1]:4321/"],
            ),
            ("file:///path ssh://host http:// https:///bad", vec![]),
        ] {
            let doc = math::Document::parse(source);
            let [markdown::Item::Paragraph(text)] = doc.content.items() else {
                panic!("expected a paragraph");
            };
            let spans =
                refine_and_merge_spans(&text.spans(style), 14.0, &style, Font::DEFAULT, true);
            let visible: String = spans.iter().map(|span| span.text.as_ref()).collect();
            assert_eq!(visible, source);
            let mut links = Vec::new();
            for span in spans.iter() {
                if let Some(url) = span.link.as_deref() {
                    assert_eq!(span.text.as_ref(), url);
                    assert_eq!(span.color, Some(style.link_color));
                    links.push(url);
                }
            }
            assert_eq!(links, expected, "{source}");
        }
    }

    #[test]
    fn bare_and_markdown_links_keep_the_same_fullwidth_path() {
        let style = prose_style();
        let url = "https://example.org/图（旧）.html";
        let doc = math::Document::parse(&format!("{url} 和 [原文]({url})"));
        let [markdown::Item::Paragraph(text)] = doc.content.items() else {
            panic!("expected a paragraph");
        };
        let spans = refine_and_merge_spans(&text.spans(style), 14.0, &style, Font::DEFAULT, true);
        let links: Vec<_> = spans
            .iter()
            .filter_map(|span| span.link.as_deref())
            .collect();
        assert_eq!(links, [url, url]);
    }

    #[test]
    fn inline_code_links_only_standalone_web_urls_and_respects_markdown_targets() {
        let style = prose_style();
        let doc = math::Document::parse(concat!(
            "`HTTP://localhost:3000/a%20b#view` `curl https://example.org` ",
            "`https://example.org -v` `http://` `file:///a` `HTTP 200` ",
            "[`https://label.test`](https://target.test)"
        ));
        let [markdown::Item::Paragraph(text)] = doc.content.items() else {
            panic!("expected a paragraph");
        };
        let spans = refine_and_merge_spans(&text.spans(style), 14.0, &style, Font::DEFAULT, true);
        let links: Vec<_> = spans
            .iter()
            .filter_map(|span| span.link.as_deref())
            .collect();
        assert_eq!(
            links,
            ["HTTP://localhost:3000/a%20b#view", "https://target.test"]
        );
        assert!(spans[0].highlight.is_some());
        assert_eq!(spans[0].color, Some(style.link_color));
    }

    #[test]
    fn prompt_preserves_windows_paths_without_changing_markdown_replies() {
        use crate::transcript::math::Document;

        let paragraph = |doc: &Document| {
            let [markdown::Item::Paragraph(text)] = doc.content.items() else {
                panic!("expected a paragraph");
            };
            text.spans(prose_style())
                .iter()
                .map(|span| span.text.as_ref())
                .collect::<String>()
        };
        for source in [
            r"apps\web\__tf-preview.html",
            r"检查 C:\repo\.config\_draft.md 和 \\server\share\__init__.py",
            r"保留 \_ 和 \*",
            "C:\\work\\\n下一行",
        ] {
            assert_eq!(paragraph(&Document::prompt(source)), source);
        }
        let source = "**路径** apps\\web\\__tf-preview.html\n`src\\_test.rs`";
        assert_eq!(
            paragraph(&Document::prompt(source)),
            "路径 apps\\web\\__tf-preview.html\nsrc\\_test.rs"
        );
        assert_eq!(paragraph(&Document::parse(r"a\_b")), "a_b");
        assert_eq!(
            paragraph(&Document::prompt(
                r"[修复 \[UI\]](ice-thread://test) 看 src\_test.rs"
            )),
            r"修复 [UI] 看 src\_test.rs"
        );
    }

    #[test]
    fn prompt_keeps_single_line_breaks_without_changing_replies_or_code() {
        use crate::transcript::math::Document;

        let source = "第一行\r\n**第二行**  \n第三行\n\n```rust\nlet x = 1;\nlet y = 2;\n```";
        let paragraph = |doc: &Document| {
            let [
                markdown::Item::Paragraph(text),
                markdown::Item::CodeBlock { code, .. },
            ] = doc.content.items()
            else {
                panic!("expected paragraph followed by code");
            };
            assert_eq!(code.trim_end(), "let x = 1;\nlet y = 2;");
            text.spans(prose_style())
                .iter()
                .map(|span| span.text.as_ref())
                .collect::<String>()
        };
        assert_eq!(
            paragraph(&Document::prompt(source)),
            "第一行\n第二行\n第三行"
        );
        assert_eq!(paragraph(&Document::parse(source)), "第一行 第二行\n第三行");
    }

    #[test]
    fn emphasis_keeps_latin_italics_and_uses_upright_cjk_fallback() {
        use iced::font::{Style, Weight};
        let italic = Font {
            style: Style::Italic,
            weight: Weight::Bold,
            ..Font::DEFAULT
        };
        let mut text = iced::widget::span("注：CMYK颜色。");
        text.font = Some(italic);
        let mut link = iced::widget::span("概念-r2.png");
        link.font = Some(italic);
        link.link = Some("concept-r2.png".to_owned());
        let spans =
            refine_and_merge_spans(&[text, link], 14.0, &prose_style(), Font::DEFAULT, false);
        let upright = Font {
            style: Style::Normal,
            ..italic
        };
        assert_eq!(spans.len(), 4);
        for (span, (text, font)) in spans.iter().zip([
            ("注：", upright),
            ("CMYK", italic),
            ("颜色。", upright),
            ("概念-r2.png", upright),
        ]) {
            assert_eq!(span.text.as_ref(), text);
            assert_eq!(span.font, Some(font));
        }
        assert_eq!(spans[3].link.as_deref(), Some("concept-r2.png"));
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
