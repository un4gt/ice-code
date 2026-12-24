//! Tree-sitter highlighting shared by file previews and Markdown code blocks.
//! Parse the document on a blocking worker and let Iced draw the prepared spans.

use std::{
    io,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use iced_core::{
    Color, Font, Theme,
    text::{Highlighter as IcedHighlighter, highlighter::Format},
};
use tree_sitter::Language;
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

pub fn check_grammars() -> std::io::Result<()> {
    for grammar in builtin::LANGUAGES.iter().chain([&builtin::MARKDOWN_INLINE]) {
        if grammar.configuration().is_none() {
            return Err(std::io::Error::other(format!(
                "Cannot load the {} grammar",
                grammar.label
            )));
        }
    }
    Ok(())
}

mod builtin;
#[cfg(feature = "wasm-grammars")]
mod pack;
#[cfg(test)]
mod tests;

#[cfg(feature = "wasm-grammars")]
pub use pack::PACKAGES;

pub struct Package {
    pub id: &'static str,
    pub label: &'static str,
    pub extensions: &'static [&'static str],
    pub version: &'static str,
    #[cfg(feature = "wasm-grammars")]
    npm: &'static str,
    #[cfg(feature = "wasm-grammars")]
    sha256: &'static str,
    #[cfg(feature = "wasm-grammars")]
    compiled: std::sync::OnceLock<HighlightConfiguration>,
}

#[cfg(not(feature = "wasm-grammars"))]
pub static PACKAGES: [Package; 0] = [];

impl Package {
    #[cfg(not(feature = "wasm-grammars"))]
    pub async fn install(&'static self, _directory: PathBuf) -> Result<(), String> {
        Err("Wasm grammars are disabled in this build".into())
    }

    pub fn installed(&self, directory: &Path) -> bool {
        self.path(directory).is_file()
    }

    pub fn remove(&self, directory: &Path) -> io::Result<()> {
        match std::fs::remove_file(self.path(directory)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn path(&self, directory: &Path) -> PathBuf {
        directory.join(format!("{}-{}.tgz", self.id, self.version))
    }
}

pub fn package_for_path(path: &Path) -> Option<&'static Package> {
    let extension = path.extension()?.to_str()?;
    package_for_extension(extension)
}

fn package_for_extension(extension: &str) -> Option<&'static Package> {
    PACKAGES.iter().find(|package| {
        package
            .extensions
            .iter()
            .any(|item| item.eq_ignore_ascii_case(extension))
    })
}

pub fn directory(userdata: &Path) -> PathBuf {
    userdata.join("languages")
}

pub fn builtin_names() -> impl Iterator<Item = &'static str> {
    builtin::LANGUAGES.iter().map(|language| language.label)
}

#[derive(Clone, Debug)]
pub struct Highlighting(Arc<[Vec<Span>]>);

impl PartialEq for Highlighting {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Debug)]
struct Span {
    range: Range<usize>,
    token: Token,
}

/// Resolve a Markdown fence tag without loading a grammar or touching the filesystem.
pub fn fence_language(tag: &str) -> Option<&'static str> {
    let name = match tag.to_ascii_lowercase().as_str() {
        "shell" | "shellscript" | "zsh" => "bash",
        "csharp" | "c#" => "c_sharp",
        _ => tag,
    };
    if let Some(grammar) = builtin::by_name(name) {
        return Some(grammar.id);
    }
    PACKAGES
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(name))
        .or_else(|| package_for_extension(name))
        .map(|package| package.id)
}

pub fn highlight_fence(
    language: &str,
    source: &str,
    directory: Option<&Path>,
) -> Option<Highlighting> {
    let package = PACKAGES.iter().find(|p| p.id == language);
    highlight_source(builtin::by_name(language), source, package.zip(directory))
}

pub fn highlight(path: &Path, source: &str, directory: &Path) -> Option<Highlighting> {
    let package = package_for_path(path).map(|package| (package, directory));
    highlight_source(builtin::for_file(path), source, package)
}

fn highlight_source(
    builtin: Option<&builtin::Builtin>,
    source: &str,
    package: Option<(&'static Package, &Path)>,
) -> Option<Highlighting> {
    let mut highlighter = Highlighter::new();
    let config = if let Some(builtin) = builtin {
        builtin.configuration()?
    } else {
        #[cfg(not(feature = "wasm-grammars"))]
        {
            let _ = package;
            return None;
        }
        #[cfg(feature = "wasm-grammars")]
        {
            let (package, directory) = package?;
            let config = package.configuration(directory).ok()?;
            highlighter
                .parser()
                .set_wasm_store(pack::store().ok()?)
                .ok()?;
            config
        }
    };
    highlight_document(source, config, &mut highlighter).ok()
}

fn highlight_document(
    source: &str,
    config: &HighlightConfiguration,
    highlighter: &mut Highlighter,
) -> Result<Highlighting, tree_sitter_highlight::Error> {
    let line_starts: Vec<_> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(index, _)| index + 1))
        .collect();
    let mut lines = vec![Vec::new(); line_starts.len()];
    let mut active = Vec::new();
    for event in highlighter.highlight(config, source.as_bytes(), None, None, |name| {
        builtin::injection(name)
    })? {
        match event? {
            HighlightEvent::HighlightStart(index) => active.push(CAPTURES[index.0].1),
            HighlightEvent::HighlightEnd => {
                active.pop();
            }
            HighlightEvent::Source { start, end } => {
                if let Some(&token) = active.last()
                    && start < end
                    && source.is_char_boundary(start)
                    && source.is_char_boundary(end)
                {
                    paint_range(&line_starts, &mut lines, source.len(), start..end, token);
                }
            }
        }
    }
    Ok(Highlighting(lines.into()))
}

fn paint_range(
    line_starts: &[usize],
    lines: &mut [Vec<Span>],
    source_len: usize,
    range: Range<usize>,
    token: Token,
) {
    let first_line = line_starts.partition_point(|&start| start <= range.start) - 1;
    for (line, spans) in lines.iter_mut().enumerate().skip(first_line) {
        let start = line_starts[line];
        if start >= range.end {
            break;
        }
        let end = line_starts
            .get(line + 1)
            .map_or(source_len, |next| next - 1);
        let from = range.start.max(start);
        let to = range.end.min(end);
        if from < to {
            spans.push(Span {
                range: (from - start)..(to - start),
                token,
            });
        }
    }
}

fn configuration(
    language: Language,
    id: &str,
    highlights: &str,
    injections: &str,
    locals: &str,
) -> Result<HighlightConfiguration, tree_sitter::QueryError> {
    let mut config = HighlightConfiguration::new(language, id, highlights, injections, locals)?;
    let captures: Vec<_> = CAPTURES.iter().map(|(name, _)| *name).collect();
    config.configure(&captures);
    Ok(config)
}

#[derive(Clone, PartialEq)]
pub struct EditorSettings {
    pub highlighting: Highlighting,
    pub dark: bool,
}

pub struct EditorHighlighter {
    settings: EditorSettings,
    line: usize,
}

pub struct StyledLine<'a> {
    spans: std::slice::Iter<'a, Span>,
    dark: bool,
}

impl Iterator for StyledLine<'_> {
    type Item = (Range<usize>, Color);

    fn next(&mut self) -> Option<Self::Item> {
        let span = self.spans.next()?;
        Some((span.range.clone(), span.token.color(self.dark)))
    }
}

impl IcedHighlighter for EditorHighlighter {
    type Settings = EditorSettings;
    type Highlight = Color;
    type Iterator<'a> = StyledLine<'a>;

    fn new(settings: &Self::Settings) -> Self {
        Self {
            settings: settings.clone(),
            line: 0,
        }
    }

    fn update(&mut self, settings: &Self::Settings) {
        self.settings = settings.clone();
        self.line = 0;
    }

    fn change_line(&mut self, line: usize) {
        self.line = line;
    }

    fn highlight_line(&mut self, text: &str) -> Self::Iterator<'_> {
        let line = self.line;
        self.line += 1;
        let spans = self
            .settings
            .highlighting
            .0
            .get(line)
            .map(Vec::as_slice)
            // While the worker parses an edit, old byte ranges may split a new UTF-8 character.
            .filter(|spans| {
                spans
                    .iter()
                    .all(|span| text.get(span.range.clone()).is_some())
            })
            .unwrap_or_default();
        StyledLine {
            spans: spans.iter(),
            dark: self.settings.dark,
        }
    }

    fn current_line(&self) -> usize {
        self.line
    }
}

pub fn format(color: &Color, _: &Theme) -> Format<Font> {
    Format {
        color: Some(*color),
        font: None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    Comment,
    String,
    Literal,
    Property,
    Keyword,
    Type,
    Function,
    Operator,
    Heading,
    Link,
}

impl Token {
    fn color(self, dark: bool) -> Color {
        let (light, night) = match self {
            Self::Comment => (0x656466u32, 0x9da3ad),
            Self::String => (0x116929, 0x98ca91),
            Self::Literal => (0x856000, 0xe8b77b),
            Self::Property => (0x914900, 0xebb584),
            Self::Keyword => (0x84328d, 0xcaa6f4),
            Self::Type => (0x225589, 0x9ec8ff),
            Self::Function => (0x554294, 0xb8b1ff),
            Self::Operator => (0x16667c, 0x87ced5),
            Self::Heading => (0x79474d, 0xe6a5ad),
            Self::Link => (0x175aa5, 0x80c8ff),
        };
        let hex = if dark { night } else { light };
        Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
    }
}

const CAPTURES: &[(&str, Token)] = &[
    ("comment", Token::Comment),
    ("string", Token::String),
    ("character", Token::String),
    ("escape", Token::Literal),
    ("number", Token::Literal),
    ("boolean", Token::Literal),
    ("constant", Token::Literal),
    ("constant.builtin", Token::Literal),
    ("type", Token::Type),
    ("constructor", Token::Type),
    ("module", Token::Type),
    ("namespace", Token::Type),
    ("function", Token::Function),
    ("method", Token::Function),
    ("property", Token::Property),
    ("attribute", Token::Property),
    ("field", Token::Property),
    ("tag", Token::Type),
    ("label", Token::Property),
    ("variable.parameter", Token::Property),
    ("variable.builtin", Token::Property),
    ("keyword", Token::Keyword),
    ("conditional", Token::Keyword),
    ("repeat", Token::Keyword),
    ("include", Token::Keyword),
    ("storageclass", Token::Keyword),
    ("operator", Token::Operator),
    ("punctuation.special", Token::Operator),
    ("markup.heading", Token::Heading),
    ("markup.link", Token::Link),
    ("markup.raw", Token::String),
    ("markup.list", Token::Operator),
    ("text.title", Token::Heading),
    ("text.uri", Token::Link),
    ("text.literal", Token::String),
    ("text.reference", Token::Link),
];
