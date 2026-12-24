use iced::{
    Padding,
    widget::{image, sensor},
};
use unicode_linebreak::linebreaks;

use super::*;

type Span = text::Span<'static, String>;

impl<'a> Viewer<'a> {
    pub(super) fn contains_math(&self, spans: &[Span]) -> bool {
        !self.formulas.is_empty()
            && spans.iter().any(|span| {
                span.text
                    .contains(|c| math::lookup(self.formulas, c).is_some())
            })
    }

    pub(super) fn paragraph_content(
        &self,
        mut spans: Arc<[Span]>,
        size: Pixels,
    ) -> Element<'a, Message> {
        let has_math = self.contains_math(&spans);
        if has_math && !self.render_math {
            for span in Arc::make_mut(&mut spans) {
                let mut text = String::with_capacity(span.text.len());
                for c in span.text.chars() {
                    if let Some(formula) = math::lookup(self.formulas, c) {
                        text.push_str(&formula.source);
                    } else {
                        text.push(c);
                    }
                }
                span.text = text.into();
            }
        }
        let needs_flow =
            (has_math && self.render_math) || spans.iter().any(|span| span.highlight.is_some());
        if !needs_flow {
            return self.fragment(spans, size, false);
        }
        let mut lines = Vec::new();
        let mut line = Vec::new();
        let mut continuation = false;
        for span in spans.iter() {
            let mut start = 0;
            for (offset, c) in span.text.char_indices() {
                let formula = math::lookup(self.formulas, c);
                if formula.is_none() && c != '\n' {
                    continue;
                }
                self.push_words(
                    &mut line,
                    span,
                    &span.text[start..offset],
                    size,
                    &mut continuation,
                );
                start = offset + c.len_utf8();
                if let Some(formula) = formula {
                    let body = self.formula(formula, span, size, continuation);
                    if formula.display {
                        flush(&mut lines, &mut line);
                        lines.push(
                            container(body)
                                .center_x(Fill)
                                .padding([size.0 * 0.35, 0.0])
                                .into(),
                        );
                    } else {
                        line.push(body);
                    }
                } else {
                    // Keep authored hard breaks in the selection, separate from soft wrapping.
                    line.push(self.selection.formula(
                        "\n".into(),
                        continuation,
                        Space::new().into(),
                    ));
                    flush(&mut lines, &mut line);
                }
                continuation = true;
            }
            self.push_words(
                &mut line,
                span,
                &span.text[start..],
                size,
                &mut continuation,
            );
        }
        flush(&mut lines, &mut line);
        column(lines).into()
    }

    fn push_words(
        &self,
        line: &mut Vec<Element<'a, Message>>,
        span: &Span,
        value: &str,
        size: Pixels,
        continuation: &mut bool,
    ) {
        if value.is_empty() {
            return;
        }
        let mut template = span.clone();
        template.text = "".into();
        // Keep a link in one rich-text span. Splitting it at hyphens would
        // give each word a separate hover target and underline.
        if span.link.is_some() || value.len() > 1024 || span.highlight.is_some() {
            template.text = value.to_owned().into();
            let fragment = self.fragment([template].into(), size, *continuation);
            // Iced paints highlight padding outside the glyph bounds. Reserve
            // it in the flow without changing the text or its selection origin.
            line.push(if span.highlight.is_some() {
                let padding = Padding::ZERO
                    .left(span.padding.left)
                    .right(span.padding.right);
                container(fragment).padding(padding).into()
            } else {
                fragment
            });
            *continuation = true;
            return;
        }
        let mut start = 0;
        for (end, _) in linebreaks(value) {
            let mut word = template.clone();
            word.text = value[start..end].to_owned().into();
            line.push(self.fragment([word].into(), size, *continuation));
            *continuation = true;
            start = end;
        }
    }

    fn fragment(
        &self,
        spans: Arc<[Span]>,
        size: Pixels,
        continuation: bool,
    ) -> Element<'a, Message> {
        let has_links = spans.iter().any(|span| span.link.is_some());
        let view = rich_text(display_spans(&spans))
            .size(size)
            .line_height(LINE_HEIGHT)
            .wrapping(Wrapping::WordOrGlyph)
            .on_link_click(std::convert::identity);
        let body = self.links(view.into(), has_links);
        // Inline code and skill highlights are separate fragments in this flow.
        let body = if spans.iter().any(|span| span.highlight.is_some()) {
            body
        } else {
            super::super::selection::body_text(self.colors, body)
        };
        self.selection.fragment(spans, size, continuation, body)
    }

    fn formula(
        &self,
        formula: &math::Formula,
        span: &Span,
        size: Pixels,
        continuation: bool,
    ) -> Element<'a, Message> {
        let source = || {
            let mut raw = span.clone();
            raw.text = formula.source.to_string().into();
            self.fragment([raw].into(), size, continuation)
        };
        let key = math::Key {
            tex: formula.tex.clone(),
            display: formula.display,
            color: span.color.unwrap_or(self.colors.text),
        };
        let body = match self.images.formulas.get(&key) {
            Some(math::State::Ready(rendered)) => {
                let em = size.0 * if formula.display { 1.15 } else { 1.0 };
                let picture = container(image(rendered.handle.clone()).expand(true))
                    .max_width(rendered.width_em * em);
                // Wrapped rows center each child. Shift asymmetric boxes so that
                // their baseline meets the surrounding text's baseline.
                let shift = if formula.display {
                    0.0
                } else {
                    (0.35 - rendered.center_em) * em
                };
                let aligned = container(picture).padding(
                    Padding::ZERO
                        .top((shift * 2.0).max(0.0))
                        .bottom((-shift * 2.0).max(0.0)),
                );
                self.selection
                    .formula(formula.source.clone(), continuation, aligned.into())
            }
            _ => source(),
        };
        // Keep the sensor mounted across cache changes. If a visible formula is
        // evicted, retry on re-entry instead of cycling through the cache each frame.
        sensor(body)
            .key(key.clone())
            .anticipate(80.0)
            .on_show(move |_| Message::LoadFormula(key.clone()))
            .on_hide(Message::FormulaHidden)
            .into()
    }
}

fn flush<'a>(lines: &mut Vec<Element<'a, Message>>, line: &mut Vec<Element<'a, Message>>) {
    if !line.is_empty() {
        lines.push(row(std::mem::take(line)).align_y(Center).wrap().into());
    }
}
