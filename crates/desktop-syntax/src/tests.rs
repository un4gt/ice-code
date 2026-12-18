use super::*;

#[test]
fn bundled_grammars_highlight_source_and_embedded_languages() {
    for alias in ["cpp", "C++", "cxx", "CC", "hpp"] {
        assert_eq!(fence_language(alias), Some("cpp"));
    }
    assert_eq!(fence_language("mermaid"), None);
    assert_eq!(fence_language(""), None);
    for (name, source) in [
        ("demo.sh", "echo 'hello' # comment"),
        ("demo.c", "int main(void) { return 0; }"),
        ("demo.hpp", "template <typename T> class Value {};"),
        ("demo.css", ".button { color: #f00; }"),
        ("demo.html", "<script>const x = 'hello';</script>"),
        (
            "demo.jsx",
            "const Component = () => <div title=\"example\" />;",
        ),
        ("demo.json", r#"{"value": 42}"#),
        (
            "demo.md",
            "# Heading\n\n**bold** and `code`\n\n```python\nprint('你好')\n```\n",
        ),
        ("demo.py", "def greet():\n    print('你好')"),
        ("demo.rs", "fn main() { println!(\"你好\"); }"),
        (
            "prek.toml",
            "# 注释\nrepo = \"你好\"\n[[repos.hooks]]\nname = \"C++\"",
        ),
        ("Demo.TS", "const value: string = 'hello';"),
        (
            "Demo.tsx",
            "const Component = (props: { title: string }) => <div>{props.title}</div>;",
        ),
        ("demo.yaml", "title: \"hello\"\nenabled: true"),
    ] {
        let spans = highlight(Path::new(name), source, Path::new(""))
            .unwrap_or_else(|| panic!("{name}: grammar not loaded"));
        let lines = source.split('\n').collect::<Vec<_>>();
        assert_eq!(spans.0.len(), lines.len(), "{name}");
        assert!(
            spans.0.iter().any(|line| !line.is_empty()),
            "{name}: no tokens colored"
        );
        for (line, spans) in lines.iter().zip(spans.0.iter()) {
            assert!(
                spans
                    .iter()
                    .all(|span| line.get(span.range.clone()).is_some()),
                "{name}: invalid UTF-8 range"
            );
        }
    }
    let markdown = highlight(
        Path::new("README.md"),
        "```js\nconst x = 'orange';\n```\n",
        Path::new(""),
    )
    .expect("Markdown grammar");
    assert!(markdown.0[1].iter().any(|span| span.token == Token::String));

    let html = highlight(
        Path::new("index.html"),
        "<style>\na { color: red; }\n</style>",
        Path::new(""),
    )
    .expect("HTML grammar");
    assert!(html.0[1].iter().any(|span| span.token == Token::Property));
}

#[test]
fn toml_color_spans_cover_unicode_and_multiline_values() {
    let source = "# 注释\nrepo = \"你好\"\nstory = '''第一行\n第二行'''\n";
    let highlighting =
        highlight(Path::new("prek.toml"), source, Path::new("")).expect("TOML grammar");
    let settings = EditorSettings {
        highlighting,
        dark: false,
    };
    let mut editor = EditorHighlighter::new(&settings);
    let mut lines = source.split('\n');
    let comment = lines.next().expect("comment");
    assert!(editor.highlight_line(comment).any(|(range, color)| {
        &comment[range] == "# 注释" && color == Token::Comment.color(false)
    }));
    let pair = lines.next().expect("assignment");
    let spans = editor.highlight_line(pair).collect::<Vec<_>>();
    assert!(
        spans
            .iter()
            .any(|(range, color)| &pair[range.clone()] == "repo"
                && *color == Token::Property.color(false))
    );
    assert!(
        spans
            .iter()
            .any(|(range, color)| &pair[range.clone()] == "\"你好\""
                && *color == Token::String.color(false))
    );
    editor.change_line(3);
    let continuation = "第二行'''";
    assert!(editor.highlight_line(continuation).any(|(range, color)| {
        &continuation[range] == continuation && color == Token::String.color(false)
    }));
}

#[cfg(feature = "wasm-grammars")]
#[tokio::test]
#[ignore = "fetches pinned npm grammar archives"]
async fn downloading_grammar_packages_enables_and_removes_highlighting()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    for (id, file, code) in [
        (
            "go",
            "main.go",
            "package main\nfunc main() { println(\"hello\") }",
        ),
        (
            "c_sharp",
            "Main.cs",
            "public class Main { string message = \"hello\"; }",
        ),
        (
            "java",
            "Main.java",
            "public class Main { String message = \"hello\"; }",
        ),
        ("lua", "main.lua", "local name = 'hello'\nprint(name)"),
        ("php", "main.php", "<?php echo 'hello'; ?>"),
        ("ruby", "main.rb", "name = 'hello'\nputs name"),
        ("zig", "main.zig", "const name = \"hello\";"),
    ] {
        let file = Path::new(file);
        let package = PACKAGES
            .iter()
            .find(|package| package.id == id)
            .ok_or("Grammar missing from settings")?;
        assert!(
            highlight(file, code, directory.path()).is_none(),
            "{id}: present before install"
        );
        package
            .install(directory.path().to_owned())
            .await
            .map_err(|error| format!("{id} installation failed: {error}"))?;
        assert!(package.installed(directory.path()));
        let spans = highlight(file, code, directory.path())
            .ok_or(format!("{id} unavailable after download"))?;
        assert!(
            spans.0.iter().any(|line| !line.is_empty()),
            "{id}: no tokens colored"
        );
        package.remove(directory.path())?;
        assert!(!package.installed(directory.path()));
        assert!(
            highlight(file, code, directory.path()).is_none(),
            "{id}: still present after remove"
        );
    }
    Ok(())
}
