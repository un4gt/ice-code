use std::{path::Path, sync::OnceLock};

use ice_grammar_api::{GrammarAsset, GrammarId, QueryText};
use libloading::Library;
use tree_sitter_highlight::HighlightConfiguration;

pub(super) struct Builtin {
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    extensions: &'static [&'static str],
    grammar: GrammarId,
    compiled: OnceLock<Option<HighlightConfiguration>>,
}

impl Builtin {
    const fn new(
        id: &'static str,
        label: &'static str,
        extensions: &'static [&'static str],
        grammar: GrammarId,
    ) -> Self {
        Self {
            id,
            label,
            extensions,
            grammar,
            compiled: OnceLock::new(),
        }
    }

    pub(super) fn configuration(&self) -> Option<&HighlightConfiguration> {
        self.compiled
            .get_or_init(|| {
                static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
                let library = LIBRARY
                    .get_or_init(|| {
                        let exe = std::env::current_exe().ok()?;
                        let root = exe.parent()?;
                        let name = libloading::library_filename("ice_grammars");
                        let updated = root
                            .join("ice-resources")
                            .join(env!("CARGO_PKG_VERSION"))
                            .join(&name);
                        let installed = if updated.is_file() {
                            updated
                        } else {
                            root.join(&name)
                        };
                        // Cargo test harnesses run inside the profile's build tree.
                        #[cfg(any(test, feature = "test-support"))]
                        let installed = if !installed.is_file()
                            && exe.file_stem().is_some_and(|stem| {
                                stem.to_string_lossy().starts_with("ice_desktop_")
                            })
                            && let Some(profile) = root
                                .ancestors()
                                .find(|path| {
                                    path.file_name()
                                        .is_some_and(|n| n == "build" || n == "deps")
                                })
                                .and_then(Path::parent)
                        {
                            profile.join(&name)
                        } else {
                            installed
                        };
                        // Only load the library at an absolute installation path. Keep it loaded
                        // for the lifetime of every Tree-sitter language and borrowed query.
                        unsafe { Library::new(installed).ok() }
                    })
                    .as_ref()?;
                // The versioned symbol and repr(C) types are shared with the grammar cdylib.
                unsafe {
                    let get = library
                        .get::<unsafe extern "C" fn(GrammarId) -> GrammarAsset>(b"ice_grammar_v1")
                        .ok()?;
                    let asset = get(self.grammar);
                    let language = tree_sitter_language::LanguageFn::from_raw(asset.language);
                    super::configuration(
                        language.into(),
                        self.id,
                        read_query_text(&asset.highlights)?,
                        read_query_text(&asset.injections)?,
                        read_query_text(&asset.locals)?,
                    )
                    .ok()
                }
            })
            .as_ref()
    }
}

/// # Safety
/// The bytes must come from the matching ABI in a library that stays loaded.
unsafe fn read_query_text<'a>(text: &QueryText) -> Option<&'a str> {
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(text.data, text.len) }).ok()
}

pub(super) static LANGUAGES: [Builtin; 14] = [
    Builtin::new("bash", "Shell", &["sh", "bash"], GrammarId::Shell),
    Builtin::new("c", "C", &["c", "h"], GrammarId::C),
    Builtin::new(
        "cpp",
        "C++",
        &[
            "cpp", "c++", "cc", "cxx", "hpp", "h++", "hh", "hxx", "ipp", "inl",
        ],
        GrammarId::Cpp,
    ),
    Builtin::new("css", "CSS", &["css"], GrammarId::Css),
    Builtin::new("html", "HTML", &["html", "htm", "xhtml"], GrammarId::Html),
    Builtin::new(
        "javascript",
        "JavaScript / JSX",
        &["js", "mjs", "cjs", "jsx"],
        GrammarId::JavaScript,
    ),
    Builtin::new(
        "json",
        "JSON",
        &["json", "jsonc", "geojson", "jsonl", "ipynb"],
        GrammarId::Json,
    ),
    Builtin::new(
        "markdown",
        "Markdown",
        &["md", "markdown", "mdown", "mkd"],
        GrammarId::Markdown,
    ),
    Builtin::new("python", "Python", &["py", "pyi", "pyw"], GrammarId::Python),
    Builtin::new("rust", "Rust", &["rs"], GrammarId::Rust),
    Builtin::new("toml", "TOML", &["toml"], GrammarId::Toml),
    Builtin::new(
        "typescript",
        "TypeScript",
        &["ts", "mts", "cts"],
        GrammarId::TypeScript,
    ),
    Builtin::new("tsx", "TSX", &["tsx"], GrammarId::Tsx),
    Builtin::new("yaml", "YAML", &["yaml", "yml"], GrammarId::Yaml),
];

pub(super) static MARKDOWN_INLINE: Builtin = Builtin::new(
    "markdown_inline",
    "Markdown inline",
    &[],
    GrammarId::MarkdownInline,
);

pub(super) fn for_file(path: &Path) -> Option<&'static Builtin> {
    let name = path.file_name()?.to_str()?;
    let syntax = match name {
        "Cargo.lock" | "Pipfile" => "toml",
        ".bashrc" | ".bash_profile" | ".profile" | ".bash_login" => "sh",
        _ => path.extension()?.to_str()?,
    };
    by_name(syntax)
}

pub(super) fn by_name(name: &str) -> Option<&'static Builtin> {
    LANGUAGES.iter().find(|language| {
        language.id.eq_ignore_ascii_case(name)
            || language
                .extensions
                .iter()
                .any(|ext| ext.eq_ignore_ascii_case(name))
    })
}

pub(super) fn injection(name: &str) -> Option<&'static HighlightConfiguration> {
    if name == "markdown_inline" {
        return MARKDOWN_INLINE.configuration();
    }
    by_name(name)?.configuration()
}
