use std::{borrow::Cow, path::Path, sync::OnceLock};

use tree_sitter::Language;
use tree_sitter_highlight::HighlightConfiguration;

use super::configuration;

pub(super) struct Builtin {
    id: &'static str,
    pub(super) label: &'static str,
    extensions: &'static [&'static str],
    queries: fn() -> Queries,
    compiled: OnceLock<Option<HighlightConfiguration>>,
}

impl Builtin {
    const fn new(
        id: &'static str,
        label: &'static str,
        extensions: &'static [&'static str],
        queries: fn() -> Queries,
    ) -> Self {
        Self {
            id,
            label,
            extensions,
            queries,
            compiled: OnceLock::new(),
        }
    }

    pub(super) fn configuration(&self) -> Option<&HighlightConfiguration> {
        self.compiled
            .get_or_init(|| {
                let queries = (self.queries)();
                configuration(
                    queries.language,
                    self.id,
                    &queries.highlights,
                    queries.injections,
                    queries.locals,
                )
                .ok()
            })
            .as_ref()
    }
}

struct Queries {
    language: Language,
    highlights: Cow<'static, str>,
    injections: &'static str,
    locals: &'static str,
}

impl Queries {
    fn new(language: Language, highlights: impl Into<Cow<'static, str>>) -> Self {
        Self {
            language,
            highlights: highlights.into(),
            injections: "",
            locals: "",
        }
    }

    fn injections(mut self, injections: &'static str) -> Self {
        self.injections = injections;
        self
    }

    fn locals(mut self, locals: &'static str) -> Self {
        self.locals = locals;
        self
    }
}

pub(super) static LANGUAGES: [Builtin; 14] = [
    Builtin::new("bash", "Shell", &["sh", "bash"], || {
        Queries::new(
            tree_sitter_bash::LANGUAGE.into(),
            tree_sitter_bash::HIGHLIGHT_QUERY,
        )
    }),
    Builtin::new("c", "C", &["c", "h"], || {
        Queries::new(
            tree_sitter_c::LANGUAGE.into(),
            tree_sitter_c::HIGHLIGHT_QUERY,
        )
    }),
    Builtin::new(
        "cpp",
        "C++",
        &[
            "cpp", "c++", "cc", "cxx", "hpp", "h++", "hh", "hxx", "ipp", "inl",
        ],
        || {
            Queries::new(
                tree_sitter_cpp::LANGUAGE.into(),
                [
                    tree_sitter_c::HIGHLIGHT_QUERY,
                    tree_sitter_cpp::HIGHLIGHT_QUERY,
                ]
                .join("\n"),
            )
        },
    ),
    Builtin::new("css", "CSS", &["css"], || {
        Queries::new(
            tree_sitter_css::LANGUAGE.into(),
            tree_sitter_css::HIGHLIGHTS_QUERY,
        )
    }),
    Builtin::new("html", "HTML", &["html", "htm", "xhtml"], || {
        Queries::new(
            tree_sitter_html::LANGUAGE.into(),
            tree_sitter_html::HIGHLIGHTS_QUERY,
        )
        .injections(tree_sitter_html::INJECTIONS_QUERY)
    }),
    Builtin::new(
        "javascript",
        "JavaScript / JSX",
        &["js", "mjs", "cjs", "jsx"],
        || {
            Queries::new(
                tree_sitter_javascript::LANGUAGE.into(),
                javascript_queries(true),
            )
            .injections(tree_sitter_javascript::INJECTIONS_QUERY)
            .locals(tree_sitter_javascript::LOCALS_QUERY)
        },
    ),
    Builtin::new(
        "json",
        "JSON",
        &["json", "jsonc", "geojson", "jsonl", "ipynb"],
        || {
            Queries::new(
                tree_sitter_json::LANGUAGE.into(),
                tree_sitter_json::HIGHLIGHTS_QUERY,
            )
        },
    ),
    Builtin::new(
        "markdown",
        "Markdown",
        &["md", "markdown", "mdown", "mkd"],
        || {
            Queries::new(
                tree_sitter_md::LANGUAGE.into(),
                tree_sitter_md::HIGHLIGHT_QUERY_BLOCK,
            )
            .injections(tree_sitter_md::INJECTION_QUERY_BLOCK)
        },
    ),
    Builtin::new("python", "Python", &["py", "pyi", "pyw"], || {
        Queries::new(
            tree_sitter_python::LANGUAGE.into(),
            tree_sitter_python::HIGHLIGHTS_QUERY,
        )
    }),
    Builtin::new("rust", "Rust", &["rs"], || {
        Queries::new(
            tree_sitter_rust::LANGUAGE.into(),
            tree_sitter_rust::HIGHLIGHTS_QUERY,
        )
        .injections(tree_sitter_rust::INJECTIONS_QUERY)
    }),
    Builtin::new("toml", "TOML", &["toml"], || {
        Queries::new(
            tree_sitter_toml_ng::LANGUAGE.into(),
            include_str!("toml.scm"),
        )
    }),
    Builtin::new("typescript", "TypeScript", &["ts", "mts", "cts"], || {
        typescript_queries(false)
    }),
    Builtin::new("tsx", "TSX", &["tsx"], || typescript_queries(true)),
    Builtin::new("yaml", "YAML", &["yaml", "yml"], || {
        Queries::new(
            tree_sitter_yaml::LANGUAGE.into(),
            tree_sitter_yaml::HIGHLIGHTS_QUERY,
        )
    }),
];

static MARKDOWN_INLINE: Builtin = Builtin::new("markdown_inline", "Markdown inline", &[], || {
    Queries::new(
        tree_sitter_md::INLINE_LANGUAGE.into(),
        tree_sitter_md::HIGHLIGHT_QUERY_INLINE,
    )
    .injections(tree_sitter_md::INJECTION_QUERY_INLINE)
});

fn javascript_queries(jsx: bool) -> Cow<'static, str> {
    if jsx {
        [
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
        ]
        .join("\n")
        .into()
    } else {
        tree_sitter_javascript::HIGHLIGHT_QUERY.into()
    }
}

fn typescript_queries(tsx: bool) -> Queries {
    let language = if tsx {
        tree_sitter_typescript::LANGUAGE_TSX
    } else {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT
    };
    Queries::new(
        language.into(),
        [
            javascript_queries(tsx).as_ref(),
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
        ]
        .join("\n"),
    )
    .locals(tree_sitter_typescript::LOCALS_QUERY)
    .injections(tree_sitter_javascript::INJECTIONS_QUERY)
}

pub(super) fn for_file(path: &Path) -> Option<&'static Builtin> {
    let name = path.file_name()?.to_str()?;
    let syntax = match name {
        "Cargo.lock" | "Pipfile" => "toml",
        ".bashrc" | ".bash_profile" | ".profile" | ".bash_login" => "sh",
        _ => path.extension()?.to_str()?,
    };
    by_name(syntax)
}

fn by_name(name: &str) -> Option<&'static Builtin> {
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
