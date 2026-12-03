//! Bundled native parsers and their matching queries. This target is shipped as
//! a dynamic library, so neither is linked into the Desktop executable.
mod grammar_api;

use grammar_api::{GrammarAsset, GrammarId};
use std::sync::OnceLock;
use tree_sitter_language::LanguageFn;

fn combined(cache: &'static OnceLock<String>, parts: &[&str]) -> &'static str {
    cache.get_or_init(|| parts.join("\n"))
}

#[unsafe(no_mangle)]
pub extern "C" fn ice_grammar_v1(id: GrammarId) -> GrammarAsset {
    use GrammarId::*;
    use tree_sitter_javascript as js;
    use tree_sitter_md as md;
    use tree_sitter_typescript as ts;

    static CPP: OnceLock<String> = OnceLock::new();
    static JSX: OnceLock<String> = OnceLock::new();
    static TYPESCRIPT: OnceLock<String> = OnceLock::new();
    static TSX: OnceLock<String> = OnceLock::new();
    let (language, highlights, injections, locals): (LanguageFn, &str, &str, &str) = match id {
        Shell => (
            tree_sitter_bash::LANGUAGE,
            tree_sitter_bash::HIGHLIGHT_QUERY,
            "",
            "",
        ),
        C => (
            tree_sitter_c::LANGUAGE,
            tree_sitter_c::HIGHLIGHT_QUERY,
            "",
            "",
        ),
        Cpp => (
            tree_sitter_cpp::LANGUAGE,
            combined(
                &CPP,
                &[
                    tree_sitter_c::HIGHLIGHT_QUERY,
                    tree_sitter_cpp::HIGHLIGHT_QUERY,
                ],
            ),
            "",
            "",
        ),
        Css => (
            tree_sitter_css::LANGUAGE,
            tree_sitter_css::HIGHLIGHTS_QUERY,
            "",
            "",
        ),
        Html => (
            tree_sitter_html::LANGUAGE,
            tree_sitter_html::HIGHLIGHTS_QUERY,
            tree_sitter_html::INJECTIONS_QUERY,
            "",
        ),
        JavaScript => (
            js::LANGUAGE,
            combined(&JSX, &[js::HIGHLIGHT_QUERY, js::JSX_HIGHLIGHT_QUERY]),
            js::INJECTIONS_QUERY,
            js::LOCALS_QUERY,
        ),
        Json => (
            tree_sitter_json::LANGUAGE,
            tree_sitter_json::HIGHLIGHTS_QUERY,
            "",
            "",
        ),
        Markdown => (
            md::LANGUAGE,
            md::HIGHLIGHT_QUERY_BLOCK,
            md::INJECTION_QUERY_BLOCK,
            "",
        ),
        MarkdownInline => (
            md::INLINE_LANGUAGE,
            md::HIGHLIGHT_QUERY_INLINE,
            md::INJECTION_QUERY_INLINE,
            "",
        ),
        Python => (
            tree_sitter_python::LANGUAGE,
            tree_sitter_python::HIGHLIGHTS_QUERY,
            "",
            "",
        ),
        Rust => (
            tree_sitter_rust::LANGUAGE,
            tree_sitter_rust::HIGHLIGHTS_QUERY,
            tree_sitter_rust::INJECTIONS_QUERY,
            "",
        ),
        Toml => (
            tree_sitter_toml_ng::LANGUAGE,
            include_str!("app/syntax/toml.scm"),
            "",
            "",
        ),
        TypeScript => (
            ts::LANGUAGE_TYPESCRIPT,
            combined(&TYPESCRIPT, &[js::HIGHLIGHT_QUERY, ts::HIGHLIGHTS_QUERY]),
            js::INJECTIONS_QUERY,
            ts::LOCALS_QUERY,
        ),
        Tsx => (
            ts::LANGUAGE_TSX,
            combined(
                &TSX,
                &[
                    js::HIGHLIGHT_QUERY,
                    js::JSX_HIGHLIGHT_QUERY,
                    ts::HIGHLIGHTS_QUERY,
                ],
            ),
            js::INJECTIONS_QUERY,
            ts::LOCALS_QUERY,
        ),
        Yaml => (
            tree_sitter_yaml::LANGUAGE,
            tree_sitter_yaml::HIGHLIGHTS_QUERY,
            "",
            "",
        ),
    };
    GrammarAsset {
        language: language.into_raw(),
        highlights: highlights.into(),
        injections: injections.into(),
        locals: locals.into(),
    }
}
