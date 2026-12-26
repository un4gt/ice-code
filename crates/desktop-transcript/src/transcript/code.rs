//! Highlight visible Markdown fences on a worker. The same spans drive painting
//! and selection, so soft wrapping never becomes part of the copied source.
use std::{collections::VecDeque, path::Path, sync::Arc};

use ice_desktop_syntax as syntax;
use ice_ui::Element;
use iced::{
    Color, Fill, Padding, Pixels, Task,
    advanced::text::Highlighter as _,
    widget::{container, rich_text, scrollable, sensor, span, text},
};
use shadcn_iced::font;
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::{Message, prose::LINE_HEIGHT, selection};

const MAX_ENTRIES: usize = 64;
const MAX_CACHE_BYTES: usize = 8 * 1024 * 1024;
const MAX_SOURCE_BYTES: usize = 256 * 1024;
static WORKERS: Semaphore = Semaphore::const_new(2);

pub type Spans = Arc<[text::Span<'static, String>]>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    code: u64,
    language: &'static str,
    dark: bool,
}

enum State {
    Pending { request: Uuid, source_bytes: usize },
    Ready(Spans, usize),
    Unavailable,
}

#[derive(Default)]
pub(super) struct Highlights {
    entries: VecDeque<(Key, State)>,
}

impl Highlights {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn view<'a>(
        &self,
        code: &'a str,
        tag: &str,
        hash: u64,
        colors: crate::style::Colors,
        wrap: bool,
        selection: &selection::Document,
        window: &SourceWindow,
    ) -> Option<Element<'a, Message>> {
        if code.is_empty() || code.len() > MAX_SOURCE_BYTES {
            return None;
        }
        let key = Key {
            code: hash,
            language: syntax::fence_language(tag)?,
            dark: colors.dark,
        };
        let cached = self.entries.iter().find(|(k, _)| *k == key);
        let spans = match cached {
            Some((_, State::Unavailable)) => return None,
            Some((_, State::Ready(spans, _))) => spans.clone(),
            _ => [span(code.to_owned()).font(font::mono())].into(),
        };
        // Keep the sensor mounted so cache eviction cannot trigger a reload
        // loop between two large blocks that are both still on screen.
        let body = window
            .view(code, &spans, wrap, selection)
            .map(|body| scroll_code_body(body, wrap, colors.code_foreground))
            .unwrap_or_else(|| source_view(spans, wrap, colors.code_foreground, selection));
        let mut visible = sensor(body).key(key).anticipate(80.0);
        if cached.is_none() {
            visible = visible
                .on_show(move |_| Message::HighlightCode(key, code.to_owned()))
                .on_hide(Message::CodeHidden);
        }
        Some(visible.into())
    }

    pub(super) fn load(
        &mut self,
        key: Key,
        source: String,
        userdata: Option<&Path>,
    ) -> Task<Message> {
        if self.entries.iter().any(|(k, _)| *k == key) {
            return Task::none();
        }
        if self.entries.len() >= MAX_ENTRIES {
            self.entries.pop_front();
        }
        let request = Uuid::new_v4();
        self.entries.push_back((
            key,
            State::Pending {
                request,
                source_bytes: source.len(),
            },
        ));
        let directory = userdata.map(syntax::directory);
        Task::perform(
            async move {
                let permit = WORKERS.acquire().await.ok()?;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    let highlighting =
                        syntax::highlight_fence(key.language, &source, directory.as_deref())?;
                    styled_spans(&source, highlighting, key.dark)
                })
                .await
                .ok()
                .flatten()
            },
            move |spans| Message::CodeHighlighted { request, spans },
        )
    }

    pub(super) fn finish(&mut self, request: Uuid, spans: Option<Spans>) {
        let Some(index) = self.entries.iter().position(
            |(_, state)| matches!(state, State::Pending { request: id, .. } if *id == request),
        ) else {
            return;
        };
        let Some((key, State::Pending { source_bytes, .. })) = self.entries.remove(index) else {
            return;
        };
        let Some(spans) = spans else {
            self.entries.push_back((key, State::Unavailable));
            return;
        };
        let bytes = size_of_val(spans.as_ref()) + source_bytes;
        let mut total = bytes;
        for (_, state) in &self.entries {
            if let State::Ready(_, size) = state {
                total += size;
            }
        }
        // Evicted blocks can be highlighted again when scrolled back into view.
        self.entries.retain(|(_, state)| {
            if total > MAX_CACHE_BYTES
                && let State::Ready(_, size) = state
            {
                total -= size;
                return false;
            }
            true
        });
        self.entries.push_back((key, State::Ready(spans, bytes)));
    }
}

fn styled_spans(source: &str, highlighting: syntax::Highlighting, dark: bool) -> Option<Spans> {
    let max_spans =
        MAX_CACHE_BYTES.saturating_sub(source.len()) / size_of::<text::Span<'static, String>>();
    let mut highlighter =
        syntax::EditorHighlighter::new(&syntax::EditorSettings { highlighting, dark });
    let mut spans = Vec::new();
    let mut offset = 0;
    let mut cursor = 0;
    for line in source.split_inclusive('\n') {
        for (range, color) in highlighter.highlight_line(line) {
            if spans.len() + 2 > max_spans {
                return None;
            }
            let start = offset + range.start;
            let end = offset + range.end;
            if cursor < start {
                spans.push(span(source.get(cursor..start)?.to_owned()).font(font::mono()));
            }
            spans.push(
                span(source.get(start..end)?.to_owned())
                    .font(font::mono())
                    .color(color),
            );
            cursor = end;
        }
        offset += line.len();
    }
    if cursor < source.len() {
        if spans.len() == max_spans {
            return None;
        }
        spans.push(span(source.get(cursor..)?.to_owned()).font(font::mono()));
    }
    Some(spans.into())
}

pub(super) fn plain_view<'a>(
    code: &'a str,
    wrap: bool,
    foreground: Color,
    selection: &selection::Document,
    window: &SourceWindow,
) -> Element<'a, Message> {
    let trimmed = code.trim_end_matches('\n');
    let size = Pixels(shadcn_iced::style::text::XS);
    let wrapping = if wrap {
        text::Wrapping::WordOrGlyph
    } else {
        text::Wrapping::None
    };
    let spans: Spans = [span(trimmed.to_owned()).font(font::mono())].into();
    if let Some(body) = window.view(trimmed, &spans, wrap, selection) {
        return scroll_code_body(body, wrap, foreground);
    }
    let label = text(trimmed.to_owned())
        .font(font::mono())
        .size(size)
        .line_height(LINE_HEIGHT)
        .wrapping(wrapping)
        .width(if wrap { Fill } else { iced::Shrink });
    let body = selection.rich(spans, size, LINE_HEIGHT.into(), wrapping, label.into());
    scroll_code_body(body, wrap, foreground)
}

pub(super) struct SourceWindow {
    pub block: super::windowing::BlockId,
    pub window: iced_virtual_list::Window,
}

impl SourceWindow {
    // Slice the already highlighted source at line boundaries. Tree-sitter
    // still sees the complete file, including multiline comments and strings.
    fn view<'a>(
        &self,
        code: &str,
        spans: &Spans,
        wrap: bool,
        selection: &selection::Document,
    ) -> Option<Element<'a, Message>> {
        use unicode_width::UnicodeWidthStr;
        const CHUNK: usize = 20;
        let text_size = shadcn_iced::style::text::XS;
        let mut starts = vec![0];
        let mut longest = 0;
        let mut lines = 0;
        let mut offset = 0;
        if code.len() < 160 || code.lines().nth(159).is_none() {
            return None;
        }
        for line in code.split_inclusive('\n') {
            if lines > 0 && lines % CHUNK == 0 {
                starts.push(offset);
            }
            if !wrap {
                longest = longest.max(line.width() + 4 * line.matches('\t').count());
            }
            lines += 1;
            offset += line.len();
        }
        starts.push(offset);
        let rows = (0..starts.len() - 1)
            .map(|index| iced_virtual_list::Row {
                key: index as u128,
                estimate: (lines - index * CHUNK).min(CHUNK) as f32 * text_size * LINE_HEIGHT,
            })
            .collect();
        let plan = self.window.plan(rows, 0.0, u64::from(wrap), 0..3);
        let mut children = Vec::new();
        let mut span_start = 0;
        let mut parts = spans.iter().peekable();
        for i in plan.indices() {
            let start = starts[i];
            let end = if i + 2 < starts.len() {
                starts[i + 1] - 1
            } else {
                starts[i + 1]
            };
            let mut chunk = Vec::new();
            while let Some(part) = parts.peek() {
                let span_end = span_start + part.text.len();
                if span_start >= end {
                    break;
                }
                if span_end > start {
                    let mut fragment = (*part).clone();
                    fragment.text = part.text
                        [start.saturating_sub(span_start)..end.min(span_end) - span_start]
                        .to_owned()
                        .into();
                    chunk.push(fragment);
                }
                if span_end > end {
                    break;
                }
                span_start = span_end;
                parts.next();
            }
            let spans: Spans = chunk.into();
            let wrapping = if wrap {
                text::Wrapping::WordOrGlyph
            } else {
                text::Wrapping::None
            };
            let body = rich_text(spans.clone())
                .size(text_size)
                .line_height(LINE_HEIGHT)
                .wrapping(wrapping);
            let text = selection.rich(
                spans,
                Pixels(text_size),
                LINE_HEIGHT.into(),
                wrapping,
                body.into(),
            );
            children.push(container(text).width(Fill).into());
        }
        let block = self.block;
        let list = plan.finish(children, move |window| Message::BlockWindow(block, window));
        let width = if wrap {
            Fill
        } else {
            iced::Length::Fixed((longest as f32 * text_size * 0.66).max(1.0))
        };
        Some(container(list).width(width).into())
    }
}

fn source_view<'a>(
    spans: Spans,
    wrap: bool,
    foreground: Color,
    selection: &selection::Document,
) -> Element<'a, Message> {
    let size = Pixels(shadcn_iced::style::text::XS);
    let wrapping = if wrap {
        text::Wrapping::WordOrGlyph
    } else {
        text::Wrapping::None
    };
    let text = rich_text(spans.clone())
        .size(size)
        .line_height(LINE_HEIGHT)
        .wrapping(wrapping);
    let body = selection.rich(spans, size, LINE_HEIGHT.into(), wrapping, text.into());
    scroll_code_body(body, wrap, foreground)
}

fn scroll_code_body<'a>(
    body: Element<'a, Message>,
    wrap: bool,
    foreground: Color,
) -> Element<'a, Message> {
    let bar = scrollable::Scrollbar::new().width(6).scroller_width(6);
    let direction = if wrap {
        scrollable::Direction::Vertical(bar)
    } else {
        scrollable::Direction::Both {
            vertical: bar,
            horizontal: bar,
        }
    };
    let scroll = scrollable(container(body).padding(Padding::from([10.0, 12.0])))
        .direction(direction)
        .style(crate::scrolling::style)
        .width(Fill);
    container(container(scroll).max_height(420.0))
        .width(Fill)
        .clip(true)
        .style(move |_| container::Style {
            text_color: Some(foreground),
            ..Default::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::super::{Transcript, prose};
    use super::*;
    use crate::style::Appearance;
    use ice_ui::test_interface::Interface;
    use iced::{
        Event, Point, Rectangle, Size,
        advanced::{
            layout::{Layout, Limits},
            mouse,
            renderer::{self, Headless, Renderer as _},
            widget::Tree,
        },
        futures::StreamExt,
        widget::markdown,
        window,
    };

    #[tokio::test]
    async fn cpp_fence_paints_tree_sitter_colors_and_preserves_source()
    -> Result<(), Box<dyn std::error::Error>> {
        let code = "template <typename T>\nstruct CheckBundle final {\n    QString batchId;\n    std::optional<T> value;\n\n    // 编译期展开遍历所有已有子项\n    const T& part() const { return *value; }\n};";
        let content = markdown::Content::parse(&format!("```cpp\n{code}\n```"));
        let workspace = Default::default();
        let mut transcript = Transcript::default();
        let mut ui = Interface::new(Size::new(580., 288.)).await?;
        let appearance = Appearance::Light;
        let colors = appearance.colors();
        let wraps = Default::default();
        let view = |images| {
            prose::view(
                content.items(),
                Uuid::nil(),
                prose::Context {
                    colors,
                    typography: Default::default(),
                    wrap_overrides: &wraps,
                    images,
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
        let redraw = || {
            Some((
                Event::Window(window::Event::RedrawRequested(iced::time::Instant::now())),
                Point::ORIGIN,
            ))
        };
        let initial = Default::default();
        let (_, messages) = ui.prepare(view(&initial), redraw());
        let [Message::HighlightCode(key, _)] = messages.as_slice() else {
            return Err("expected one visible C++ fence".into());
        };
        assert_eq!(key.language, "cpp");
        let request = messages[0].clone();
        let task = transcript.update(request.clone(), None, None);
        assert!(iced_runtime::task::into_stream(transcript.update(request, None, None)).is_none());
        let mut stream = iced_runtime::task::into_stream(task).ok_or("missing highlight task")?;
        let Some(iced_runtime::Action::Output(message)) = stream.next().await else {
            return Err("missing highlight response".into());
        };
        let Message::CodeHighlighted {
            spans: Some(spans), ..
        } = &message
        else {
            return Err("C++ grammar unavailable".into());
        };
        assert_eq!(
            spans.iter().map(|s| s.text.as_ref()).collect::<String>(),
            code
        );
        let expected: Vec<_> = ["struct", "QString", "// 编译期展开遍历所有已有子项"]
            .into_iter()
            .map(|part| {
                spans
                    .iter()
                    .find(|s| s.text == part)
                    .and_then(|s| s.color)
                    .ok_or(part)
            })
            .collect::<Result<_, _>>()?;
        assert_ne!(expected[0], expected[1]);
        assert_ne!(expected[1], expected[2]);
        let _ = transcript.update(message, None, None);
        assert!(ui.prepare(view(&transcript.images), redraw()).1.is_empty());
        let mut element = view(&transcript.images);
        let size = Size::new(580, 288);
        let viewport = Rectangle::with_size(ui.viewport);
        let mut tree = Tree::new(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(
            &mut tree,
            &ui.renderer,
            &Limits::new(Size::ZERO, ui.viewport),
        );
        ui.renderer.reset(viewport);
        widget.draw(
            &tree,
            &mut ui.renderer,
            &appearance.theme(),
            &renderer::Style {
                text_color: colors.text,
            },
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &viewport,
        );
        let pixels = ui.renderer.screenshot(size, 1.0, colors.background);
        for color in expected {
            assert!(
                pixels.as_chunks::<4>().0.contains(&color.into_rgba8()),
                "missing {color:?}"
            );
        }
        Ok(())
    }
}
