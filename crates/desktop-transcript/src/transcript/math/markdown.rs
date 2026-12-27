//! Protect math before Markdown consumes backslashes, underscores or table pipes.
use std::{ops::Range, sync::Arc};

use iced::widget::markdown;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};

use super::MAX_SOURCE_BYTES;

pub(in crate::transcript) struct Document {
    pub(in crate::transcript) content: markdown::Content,
    pub(in crate::transcript) formulas: Vec<Formula>,
}

pub(in crate::transcript) struct Formula {
    pub(in crate::transcript) source: Arc<str>,
    pub(in crate::transcript) tex: Arc<str>,
    pub(in crate::transcript) display: bool,
}

// Reserve a small range in the supplementary private use area, local to each document.
const FIRST: u32 = 0xff000;
const MAX_FORMULAS: usize = 512;

fn is_marker(c: char) -> bool {
    (FIRST..FIRST + MAX_FORMULAS as u32).contains(&(c as u32))
}

pub(in crate::transcript) fn lookup(formulas: &[Formula], c: char) -> Option<&Formula> {
    formulas.get((c as u32).checked_sub(FIRST)? as usize)
}

pub(in crate::transcript) fn protect(source: &str) -> (std::borrow::Cow<'_, str>, Vec<Formula>) {
    let mut output = Output::default();
    if (source.contains('$')
        || source.contains(r"\(")
        || source.contains(r"\[")
        || ((source.contains("~~~") || source.contains("```"))
            && source
                .as_bytes()
                .windows(4)
                .any(|s| s.eq_ignore_ascii_case(b"math"))))
        && !source.contains(is_marker)
    {
        output.scan(source);
    }
    if output.formulas.is_empty() {
        (source.into(), output.formulas)
    } else {
        output.text.push_str(&source[output.copied..]);
        (output.text.into(), output.formulas)
    }
}

pub(in crate::transcript) fn parser(source: &str) -> Parser<'_> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS;
    Parser::new_ext(source, options)
}

/// Keep the user's line breaks and literal backslashes in rendered prompts.
/// Work from parser offsets so code, link destinations and formulas stay intact.
pub(in crate::transcript) fn prompt_content(source: &str) -> markdown::Content {
    if !source.contains(['\n', '\r', '\\']) {
        return markdown::Content::parse(source);
    }
    let mut output = String::new();
    let mut copied = 0;
    let mut protected_until = 0;
    for (event, range) in parser(source).into_offset_iter() {
        match event {
            // Link labels (including generated thread chips) can contain
            // intentional Markdown escapes. Code already renders literally.
            Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_)) => {
                protected_until = protected_until.max(range.end);
            }
            Event::SoftBreak => {
                output.push_str(&source[copied..range.start]);
                output.push_str("  \n");
                copied = range.end;
            }
            Event::HardBreak
                if range.start >= protected_until && source[range.clone()].starts_with('\\') =>
            {
                output.push_str(&source[copied..range.start]);
                output.push_str("\\\\  \n");
                copied = range.end;
            }
            // A Markdown escape leaves its backslash just outside the text range.
            // Quote both characters and the rest of a delimiter run so a filename
            // like \__init__.py cannot turn into emphasis on the second parse.
            Event::Text(_)
                if range.start >= protected_until
                    && range.start > copied
                    && source[..range.start].ends_with('\\') =>
            {
                let start = range.start;
                let Some(escaped) = source[range]
                    .chars()
                    .next()
                    .filter(char::is_ascii_punctuation)
                else {
                    continue;
                };
                let mut end = start + 1;
                if matches!(escaped, '_' | '*' | '~') {
                    while source[end..].starts_with(escaped) {
                        end += 1;
                    }
                }
                output.push_str(&source[copied..start - 1]);
                for ch in source[start - 1..end].chars() {
                    output.push('\\');
                    output.push(ch);
                }
                copied = end;
            }
            _ => {}
        }
    }
    if copied == 0 {
        return markdown::Content::parse(source);
    }
    output.push_str(&source[copied..]);
    markdown::Content::parse(&output)
}

impl Document {
    pub(in crate::transcript) fn prompt(source: &str) -> Self {
        let (markdown, formulas) = protect(source);
        Self {
            content: prompt_content(&markdown),
            formulas,
        }
    }

    pub(in crate::transcript) fn parse(source: &str) -> Self {
        let (markdown, formulas) = protect(source);
        Self {
            content: markdown::Content::parse(&markdown),
            formulas,
        }
    }

    pub(in crate::transcript) fn append(&mut self, source: &str, delta: &str) {
        // Ordinary streamed text can still use Iced's incremental paragraph parser.
        // Re-evaluate when a closing delimiter or a Markdown boundary could change a match.
        let previous = &source[..source.len() - delta.len()];
        let may_close = delta.contains('$')
            || delta.contains([')', ']']) && (previous.ends_with('\\') || delta.contains('\\'))
            || delta.contains(['`', '~']) && (source.contains("~~~") || source.contains("```"));
        let may_reclassify = !self.formulas.is_empty()
            && (previous.ends_with('$')
                || delta.contains(['`', '>', ']', ')', ':', '('])
                || delta.contains(is_marker));
        if may_close || may_reclassify {
            *self = Self::parse(source);
        } else {
            self.content.push_str(delta);
        }
    }
}

#[derive(Default)]
struct Output {
    text: String,
    copied: usize,
    formulas: Vec<Formula>,
}

impl Output {
    fn scan(&mut self, source: &str) {
        let parser = parser(source);
        let mut protected: Vec<(Range<usize>, bool)> = parser
            .reference_definitions()
            .iter()
            .map(|(_, definition)| (definition.span.clone(), false))
            .collect();
        for (event, range) in parser.into_offset_iter() {
            let math_fence = match event {
                Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                    info.trim().eq_ignore_ascii_case("math")
                }
                Event::Start(
                    Tag::CodeBlock(_)
                    | Tag::Link { .. }
                    | Tag::Image { .. }
                    | Tag::HtmlBlock
                    | Tag::MetadataBlock(_),
                )
                | Event::Code(_)
                | Event::InlineHtml(_)
                | Event::Html(_) => false,
                _ => continue,
            };
            protected.push((range, math_fence));
        }
        protected.sort_by_key(|(range, _)| range.start);
        let mut start = 0;
        for (range, math_fence) in protected {
            if range.start >= start {
                self.scan_text(source, start..range.start);
                if math_fence && let Some(tex) = fenced_math(&source[range.clone()]) {
                    self.insert(source, range.clone(), tex, true);
                }
            }
            start = start.max(range.end);
        }
        self.scan_text(source, start..source.len());
    }

    fn scan_text(&mut self, source: &str, range: Range<usize>) {
        let mut pos = range.start;
        while let Some(offset) = source[pos..range.end].find(['$', '\\']) {
            pos += offset;
            let rest = &source[pos..range.end];
            let (close, display) = if rest.starts_with("$$") {
                ("$$", true)
            } else if rest.starts_with('$') && !rest[1..].starts_with(char::is_whitespace) {
                ("$", false)
            } else if rest.starts_with(r"\(") {
                (r"\)", false)
            } else if rest.starts_with(r"\[") {
                (r"\]", true)
            } else {
                // Escaped dollar signs and doubled backslashes are literal Markdown.
                pos += if rest.starts_with(r"\$") || rest.starts_with(r"\\") {
                    2
                } else {
                    1
                };
                continue;
            };
            let begin = pos;
            pos += close.len();
            let body = &source[pos..range.end];
            let Some(end) = closing_offset(body, close, display) else {
                continue;
            };
            let tex = &body[..end];
            let after = pos + end + close.len();
            if close == "$"
                && (tex.ends_with(char::is_whitespace)
                    || source[after..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                    || tex.ends_with(['，', '。', '、', '；', '：', ',', ';', ':'])
                    || body[end..].starts_with("$$"))
            {
                continue;
            }
            self.insert(source, begin..after, tex, display);
            pos = after;
        }
    }

    fn insert(&mut self, source: &str, range: Range<usize>, tex: &str, display: bool) {
        let tex = tex.trim();
        if tex.is_empty() || tex.len() > MAX_SOURCE_BYTES || self.formulas.len() >= MAX_FORMULAS {
            return;
        }
        let Some(marker) = char::from_u32(FIRST + self.formulas.len() as u32) else {
            return;
        };
        self.text.push_str(&source[self.copied..range.start]);
        self.text.push(marker);
        self.copied = range.end;
        self.formulas.push(Formula {
            source: source[range].into(),
            tex: tex.into(),
            display,
        });
    }
}

fn closing_offset(body: &str, close: &str, display: bool) -> Option<usize> {
    let mut escaped = false;
    for (index, c) in body.char_indices() {
        if index > MAX_SOURCE_BYTES || (!display && c == '\n') || body[index..].starts_with("\n\n")
        {
            return None;
        }
        if !escaped && body[index..].starts_with(close) {
            return Some(index);
        }
        escaped = !escaped && c == '\\';
    }
    None
}

fn fenced_math(source: &str) -> Option<&str> {
    let (first, rest) = source.split_once('\n')?;
    let (tex, last) = rest.trim_end().rsplit_once('\n')?;
    let fence = first.trim_start().chars().next()?;
    let count = first
        .trim_start()
        .chars()
        .take_while(|&c| c == fence)
        .count();
    let last = last.trim();
    (last.len() >= count && last.chars().all(|c| c == fence)).then_some(tex)
}
