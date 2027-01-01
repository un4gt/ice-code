//! Measure text in transcript coordinates, including nested code-block scrollers.
use std::{cell::OnceCell, collections::HashMap, ops::Range, sync::Arc};

use iced::{
    Font, Pixels, Point, Rectangle, Size, Vector,
    advanced::{
        graphics::text::Paragraph,
        text::{self, Paragraph as _},
        widget::{Id, Operation, operation::Scrollable},
    },
};

type Spans = Arc<[text::Span<'static, String>]>;

#[derive(Clone)]
pub(super) enum Source {
    Rich {
        spans: Spans,
        size: Pixels,
        line_height: text::LineHeight,
        wrap: text::Wrapping,
        continuation: bool,
    },
    Formula {
        content: Arc<str>,
        continuation: bool,
    },
    #[cfg_attr(not(test), allow(dead_code))]
    Code { content: Arc<str>, size: f32 },
}

struct Part {
    bounds: Rectangle,
    clip: Rectangle,
    bytes: Range<usize>,
    source: Source,
    paragraph: OnceCell<Option<Paragraph>>,
}

impl Part {
    fn paragraph(&self, content: &str, font: Font) -> Option<&Paragraph> {
        self.paragraph
            .get_or_init(|| {
                let bounds = Size::new(self.bounds.width + 0.01, f32::INFINITY);
                let format = text::Text {
                    content: (),
                    bounds,
                    size: Pixels(0.0),
                    font,
                    line_height: Default::default(),
                    align_x: Default::default(),
                    align_y: iced::alignment::Vertical::Top,
                    shaping: text::Shaping::Advanced,
                    wrapping: text::Wrapping::WordOrGlyph,
                };
                Some(match &self.source {
                    Source::Rich {
                        spans,
                        size,
                        line_height,
                        wrap,
                        ..
                    } => Paragraph::with_spans(text::Text {
                        size: *size,
                        line_height: *line_height,
                        wrapping: *wrap,
                        ..format.with_content(spans.as_ref())
                    }),
                    Source::Formula { .. } => return None,
                    Source::Code { size, .. } => Paragraph::with_text(text::Text {
                        size: Pixels(*size),
                        font: shadcn_iced::font::mono(),
                        line_height: text::LineHeight::Relative(1.625),
                        ..format.with_content(content)
                    }),
                })
            })
            .as_ref()
    }
}

#[derive(Default)]
pub(super) struct Geometry {
    pub(super) text: String,
    replies: Vec<(uuid::Uuid, Range<usize>)>,
    parts: Vec<Part>,
}

impl Geometry {
    pub(super) fn citation(
        &self,
        thread: &str,
        range: Range<usize>,
    ) -> Option<ice::prompt_context::Citation> {
        let (id, reply) = self
            .replies
            .iter()
            .find(|(_, r)| r.start <= range.start && range.end <= r.end)?;
        let before = self.text.get(reply.start..range.start)?;
        let after = self.text.get(range.end..reply.end)?;
        let text = self.text.get(range)?.to_owned();
        if text.trim().is_empty() {
            return None;
        }
        Some(ice::prompt_context::Citation {
            environment: String::new(),
            thread: thread.to_owned(),
            message: id.to_string(),
            text,
            start: before.encode_utf16().count(),
            prefix: before
                .chars()
                .rev()
                .scan(0, |units, c| {
                    *units += c.len_utf16();
                    (*units <= 32).then_some(c)
                })
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect(),
            suffix: ice::prompt_context::bounded(after, 32).to_owned(),
            comment: String::new(),
        })
    }

    pub(super) fn locate(&self, citation: &ice::prompt_context::Citation) -> Option<Range<usize>> {
        let id = uuid::Uuid::parse_str(&citation.message).ok()?;
        let (_, range) = self.replies.iter().find(|(key, _)| *key == id)?;
        let source = self.text.get(range.clone())?;
        let first = citation.text.chars().next()?;
        let selection = |index: usize| {
            let start = range.start + index;
            start..start + citation.text.len()
        };
        // Links use UTF-16 offsets relative to the reply. An unchanged reply
        // can resolve directly without scanning every occurrence on each layout.
        let before = ice::prompt_context::bounded(source, citation.start);
        if before.ends_with(&citation.prefix)
            && let Some(after) = source[before.len()..].strip_prefix(&citation.text)
            && after.starts_with(&citation.suffix)
        {
            return Some(selection(before.len()));
        }

        // Matching the whole quote with match_indices skips overlapping hits.
        // Check each possible first character and rank by context, then distance.
        let mut units = 0;
        let mut previous = 0;
        let index = source
            .match_indices(first)
            .filter(|(i, _)| source[*i..].starts_with(&citation.text))
            .min_by_key(|(i, _)| {
                units += source[previous..*i].encode_utf16().count();
                previous = *i;
                let left = source[..*i].ends_with(&citation.prefix);
                let right = source[*i + citation.text.len()..].starts_with(&citation.suffix);
                (
                    !left as usize + !right as usize,
                    units.abs_diff(citation.start),
                )
            })?
            .0;
        Some(selection(index))
    }

    pub(super) fn formula_at(&self, position: Point) -> Option<Range<usize>> {
        self.parts
            .iter()
            .find(|part| {
                matches!(part.source, Source::Formula { .. })
                    && part.bounds.contains(position)
                    && part.clip.contains(position)
            })
            .map(|part| part.bytes.clone())
    }

    pub(super) fn contains(&self, position: Point) -> bool {
        self.parts
            .iter()
            .any(|part| part.bounds.contains(position) && part.clip.contains(position))
    }

    pub(super) fn hit(&self, position: Point, nearest: bool, font: Font) -> Option<usize> {
        let candidates = self.parts.iter().filter_map(|part| {
            let visible = part.bounds.intersection(&part.clip)?;
            (nearest || visible.contains(position)).then(|| (visible.distance(position), part))
        });
        let (_, part) = candidates.min_by(|a, b| a.0.total_cmp(&b.0))?;
        let content = &self.text[part.bytes.clone()];
        let Some(paragraph) = part.paragraph(content, font) else {
            return Some(if position.x < part.bounds.center_x() {
                part.bytes.start
            } else {
                part.bytes.end
            });
        };
        let buffer = paragraph.buffer();
        let local = position - part.bounds.position();
        let hit = buffer.hit(local.x, local.y)?;
        let start = content
            .split_inclusive('\n')
            .take(hit.line)
            .map(str::len)
            .sum::<usize>();
        Some(part.bytes.start + (start + hit.index).min(content.len()))
    }

    pub(super) fn highlights(
        &self,
        selected: Range<usize>,
        viewport: Rectangle,
        font: Font,
        mut draw: impl FnMut(Rectangle),
    ) {
        for part in &self.parts {
            let start = part.bytes.start.max(selected.start);
            let end = part.bytes.end.min(selected.end);
            if start >= end {
                continue;
            }
            let Some(clip) = part
                .clip
                .intersection(&viewport)
                .and_then(|c| c.intersection(&part.bounds))
            else {
                continue;
            };
            let content = &self.text[part.bytes.clone()];
            let Some(paragraph) = part.paragraph(content, font) else {
                draw(clip);
                continue;
            };
            let cursor = |offset| {
                let before = &content[..offset - part.bytes.start];
                cosmic_text::Cursor::new(
                    before.bytes().filter(|b| *b == b'\n').count(),
                    before.rsplit('\n').next().map_or(0, str::len),
                )
            };
            let from = cursor(start);
            let to = cursor(end);
            for run in paragraph.buffer().layout_runs() {
                if let Some((x, width)) = run.highlight(from, to)
                    && let Some(rect) = (Rectangle {
                        x: part.bounds.x + x,
                        y: part.bounds.y + run.line_top,
                        width,
                        height: run.line_height,
                    })
                    .intersection(&clip)
                {
                    draw(rect);
                }
            }
        }
    }
}

#[derive(Clone)]
struct Code {
    source: Source,
    bytes: Range<usize>,
    next: usize,
    started: bool,
}

pub(super) struct Collect<'a> {
    pub(super) replies: Option<&'a HashMap<Id, uuid::Uuid>>,
    entering_reply: Option<uuid::Uuid>,
    pub(super) geometry: Geometry,
    sources: &'a HashMap<Id, Source>,
    offset: Vector,
    clip: Rectangle,
    scroll: Option<(Vector, Rectangle)>,
    prompt_clip: Option<Rectangle>,
    code: Option<Code>,
    entering_code: Option<Code>,
    in_scroller: bool,
}

impl<'a> Collect<'a> {
    pub(super) fn new(sources: &'a HashMap<Id, Source>, bounds: Rectangle) -> Self {
        Self {
            replies: None,
            entering_reply: None,
            geometry: Geometry::default(),
            sources,
            offset: Point::ORIGIN - bounds.position(),
            clip: Rectangle::with_size(bounds.size()),
            scroll: None,
            prompt_clip: None,
            code: None,
            entering_code: None,
            in_scroller: false,
        }
    }
    fn part(&mut self, bounds: Rectangle, bytes: Range<usize>, source: Source) {
        self.geometry.parts.push(Part {
            bounds: bounds + self.offset,
            clip: self.clip,
            bytes,
            source,
            paragraph: OnceCell::new(),
        });
    }
}

impl Operation for Collect<'_> {
    fn custom(&mut self, _: Option<&Id>, bounds: Rectangle, state: &mut dyn std::any::Any) {
        if state.is::<super::PromptClip>() {
            self.prompt_clip = Some(bounds + self.offset);
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if let Some(reply) = id.and_then(|id| self.replies?.get(id)) {
            self.entering_reply = Some(*reply);
            return;
        }
        let Some(source) = id.and_then(|id| self.sources.get(id)) else {
            return;
        };
        let continuation = matches!(
            source,
            Source::Rich {
                continuation: true,
                ..
            } | Source::Formula {
                continuation: true,
                ..
            }
        );
        if !continuation && !self.geometry.text.is_empty() {
            self.geometry.text.push_str("\n\n");
        }
        let start = self.geometry.text.len();
        match source {
            Source::Formula { content, .. } => {
                self.geometry.text.push_str(content);
                self.part(bounds, start..self.geometry.text.len(), source.clone());
            }
            Source::Rich { spans, .. } => {
                for span in spans.iter() {
                    self.geometry.text.push_str(&span.text);
                }
                self.part(bounds, start..self.geometry.text.len(), source.clone());
            }
            Source::Code { content, .. } => {
                self.geometry.text.push_str(content);
                self.entering_code = Some(Code {
                    source: source.clone(),
                    bytes: start..self.geometry.text.len(),
                    next: start,
                    started: false,
                });
            }
        }
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        self.scroll = Some((translation, bounds + self.offset));
    }

    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation)) {
        let reply = self.entering_reply.take();
        let from = self.geometry.text.len();
        let parent_code = self
            .entering_code
            .take()
            .map(|code| self.code.replace(code));
        let previous = (self.offset, self.clip, self.in_scroller);
        if let Some(bounds) = self.prompt_clip.take() {
            self.clip = self.clip.intersection(&bounds).unwrap_or_default();
        }
        if let Some((translation, bounds)) = self.scroll.take() {
            self.offset -= translation;
            self.clip = self.clip.intersection(&bounds).unwrap_or_default();
            self.in_scroller = true;
        }
        visit(self);
        if let Some(reply) = reply
            && self.geometry.text.len() > from
        {
            let start = if self.geometry.text[from..].starts_with("\n\n") && from > 0 {
                from + 2
            } else {
                from
            };
            self.geometry
                .replies
                .push((reply, start..self.geometry.text.len()));
        }
        if let Some(parent) = parent_code {
            self.code = parent;
        }
        (self.offset, self.clip, self.in_scroller) = previous;
    }

    fn text(&mut self, _: Option<&Id>, bounds: Rectangle, token: &str) {
        // The code widget exposes the rendered tokens inside its scrollers. Map them
        // back to the original source so soft wraps and syntax colors add no newlines.
        let Some(code) = self.code.as_mut().filter(|_| self.in_scroller) else {
            return;
        };
        if code.started && self.geometry.text[code.next..code.bytes.end].starts_with('\n') {
            code.next += 1;
        }
        code.started = true;
        let rest = &self.geometry.text[code.next..code.bytes.end];
        if !rest.starts_with(token) {
            return;
        }
        let bytes = code.next..code.next + token.len();
        code.next = bytes.end;
        let source = code.source.clone();
        self.part(bounds, bytes, source);
    }
}

#[cfg(test)]
mod tests {
    use super::Geometry;
    use ice::prompt_context::Citation;

    #[test]
    fn overlapping_citations_round_trip_and_follow_the_original_context() -> Result<(), &'static str>
    {
        let message = uuid::Uuid::new_v4();
        let previous = "哈哈哈\n\n";
        let reply = |body: &str| Geometry {
            text: format!("{previous}{body}"),
            replies: vec![(message, previous.len()..previous.len() + body.len())],
            ..Geometry::default()
        };
        let original = reply("🦀哈哈哈！");
        let start = previous.len() + "🦀哈".len();
        let selected = start..start + "哈哈".len();
        let mut quote = original
            .citation("thread", selected.clone())
            .ok_or("missing citation")?;
        assert_eq!(quote.start, 3);
        assert_eq!(quote.text, "哈哈");
        quote.environment = "env".into();
        let mut quote = Citation::parse(&quote.url()).ok_or("invalid citation URL")?;
        assert_eq!(original.locate(&quote), Some(selected.clone()));

        // The saved position still contains the quote, but only the later
        // occurrence has both the original prefix and suffix.
        let shifted = reply("🦀哈哈哈？🦀哈哈哈！");
        let shifted_start = previous.len() + "🦀哈哈哈？🦀哈".len();
        assert_eq!(
            shifted.locate(&quote),
            Some(shifted_start..shifted_start + "哈哈".len())
        );
        quote.prefix.clear();
        quote.suffix.clear();
        assert_eq!(original.locate(&quote), Some(selected));
        assert_eq!(reply("哈").locate(&quote), None);
        Ok(())
    }
}
