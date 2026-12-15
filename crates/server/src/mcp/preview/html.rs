use crate::mcp::tools::{Error, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use lol_html::{RewriteStrSettings, element, html_content::ContentType, rewrite_str, text};
use percent_encoding::percent_decode_str;
use regex::Regex;
use std::{
    cell::RefCell,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::LazyLock,
};

const MAX_IMAGE: u64 = 10 * 1024 * 1024;
pub(crate) const MAX_PAGE: usize = 25 * 1024 * 1024;
const BOOTSTRAP: &str = concat!(
    "<style id=\"t3-theme\">",
    include_str!("theme.css"),
    "</style><script>",
    include_str!("bootstrap.js"),
    "</script>"
);

pub(super) struct Prepared {
    pub html: String,
    pub missing: Vec<String>,
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_owned())
}

pub(super) fn local_file(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            return matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
                && !path.as_os_str().to_string_lossy()[prefix.as_os_str().len()..].contains(':');
        }
    }
    !path.to_string_lossy().starts_with("//")
}

fn local_path(src: &str, base: Option<&Path>) -> Option<PathBuf> {
    if src.starts_with("//") || src.starts_with(r"\\") || src.contains('\0') {
        return None;
    }
    if let Ok(url) = url::Url::parse(src) {
        if url.scheme() == "file" {
            return url
                .host_str()
                .is_none()
                .then(|| url.to_file_path().ok())
                .flatten()
                .filter(|p| !p.to_string_lossy().starts_with(r"\\"));
        }
        if url.scheme().len() > 1 {
            return None;
        }
    }
    let path = Path::new(src);
    if path.is_absolute() {
        Some(path.into())
    } else {
        base.map(|dir| dir.join(path))
    }
}

fn mime(bytes: &[u8]) -> io::Result<&'static str> {
    if matches!(
        bytes.get(4..12),
        Some(b"ftypavif" | b"ftypavis" | b"ftypmif1")
    ) {
        return Ok("image/avif");
    }
    if let Ok(format) = image::guess_format(bytes)
        && matches!(
            format,
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::Gif
                | image::ImageFormat::WebP
                | image::ImageFormat::Bmp
                | image::ImageFormat::Ico
                | image::ImageFormat::Avif
        )
        && (format != image::ImageFormat::Bmp || bytes.get(6..10) == Some(&[0; 4]))
    {
        return Ok(format.to_mime_type());
    }
    if let Ok(text) = std::str::from_utf8(bytes)
        && let Ok(xml) = roxmltree::Document::parse(text)
        && xml.root_element().tag_name().name() == "svg"
    {
        return Ok("image/svg+xml");
    }
    Err(invalid(
        "Expected an image file with a valid image signature",
    ))
}

struct Images<'a> {
    base: Option<&'a Path>,
    full: bool,
    total: usize,
    missing: Vec<String>,
}
impl Images<'_> {
    fn record_missing(&mut self, raw: &str) {
        if self.missing.len() < 100 && !self.missing.iter().any(|s| s == raw) {
            self.missing.push(raw.to_owned());
        }
    }

    fn inline(&mut self, raw: &str, explicit: bool) -> io::Result<Option<String>> {
        static IMAGE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\.(?:png|jpe?g|gif|webp|avif|bmp|ico|svg)$").expect("image extensions")
        });
        if raw.len() > 8192 || raw.starts_with("data:") {
            return Ok(None);
        }
        let (file, fragment) = raw
            .split_once('#')
            .map_or((raw, None), |(p, s)| (p, Some(s)));
        if !explicit && !IMAGE.is_match(file) {
            return Ok(None);
        }
        let literal = if file.as_bytes().get(1) == Some(&b':') {
            file.replace(r"\\", r"\")
        } else {
            file.to_owned()
        };
        let Some(mut path) = local_path(&literal, self.base) else {
            // Snippets have no directory to resolve relative filenames against.
            // Preserve remote URLs exactly, including protocol-relative ones.
            if explicit
                && !literal.is_empty()
                && !literal.starts_with("//")
                && url::Url::parse(&literal).is_err()
            {
                self.record_missing(raw);
            }
            return Ok(None);
        };
        if !local_file(&path) {
            return Err(invalid("Expected a local image file"));
        }
        if !self.full {
            return Err(invalid(
                "Inline local images as data URLs in supervised threads",
            ));
        }
        if !path.is_file()
            && let Ok(decoded) = percent_decode_str(&literal).decode_utf8()
            && let Some(candidate) = local_path(&decoded, self.base)
        {
            if !local_file(&candidate) {
                return Err(invalid("Expected a local image file"));
            }
            path = candidate;
        }
        if !path.is_file() {
            self.record_missing(raw);
            return Ok(None);
        }
        let path = path.canonicalize()?;
        if !local_file(&path) {
            return Err(invalid("Expected a local image file"));
        }
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(MAX_IMAGE + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_IMAGE {
            return Err(invalid("Local image exceeds 10 MiB"));
        }
        let kind = mime(&bytes)?;
        let mut data = format!("data:{kind};base64,{}", STANDARD.encode(&bytes));
        if let Some(id) = fragment {
            data.push('#');
            data.push_str(id);
        }
        self.total += data.len().saturating_sub(raw.len());
        if self.total > MAX_PAGE {
            return Err(invalid("Rendered page exceeds 25 MiB"));
        }
        Ok(Some(data))
    }

    fn code(&mut self, source: &str, script: bool) -> io::Result<String> {
        static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r#"(?isx)
                /\*.*?(?:\*/|$)
                |url\(\s*(?:"([^"]*)"|'([^']*)'|([^'"\s)]+))\s*\)
                |"((?:\\.|[^"\\])*)"
                |'((?:\\.|[^'\\])*)'
                |\x60((?:\\.|[^\x60\\])*)\x60
                |(?:^|[^\w.+/\\-])([+-]?(?:\d+(?:\.\d+)?|\.\d+)(?:e[+-]?\d+)?[sld]?v(?:h|b|max))\b
            "#,
            )
            .expect("CSS tokens")
        });
        static STYLE_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)(?:\.style(?:\.\w+)?\s*=|\.style\.setProperty\([^,]+,|(?:min|max)?height\s*:)\s*$")
                .expect("JavaScript style assignment")
        });
        let mut output = String::with_capacity(source.len());
        let mut pos = 0;
        for token in TOKENS.captures_iter(source) {
            if let Some(unit) = token.get(7) {
                return Err(invalid(&format!(
                    "Viewport unit {} makes the embedded frame resize in a loop. Use content height or fixed pixels.",
                    unit.as_str()
                )));
            }
            let Some(value) = (1..=6).find_map(|n| token.get(n)) else {
                continue;
            };
            let is_url = token.get(1).or(token.get(2)).or(token.get(3)).is_some();
            if !is_url && !script {
                continue;
            }
            let raw = value.as_str();
            let before = &source[..value.start().saturating_sub(1)];
            let context = &before[before.ceil_char_boundary(before.len().saturating_sub(256))..];
            let replace = if is_url || !script {
                self.inline(raw, false)?
            } else if raw.contains("url(")
                || raw.contains("<style")
                || raw.contains(':') && !raw.contains("://") && raw.as_bytes().get(1) != Some(&b':')
                || STYLE_ASSIGNMENT.is_match(context)
            {
                // Treat JavaScript strings as CSS only when used as styles.
                // Leave ordinary strings and URLs (including data:) untouched.
                if raw.starts_with("data:")
                    || raw.starts_with("https://")
                    || raw.starts_with("http://")
                {
                    continue;
                }
                if raw.contains('<') && raw.contains("style") {
                    static INLINE_STYLE: LazyLock<Regex> = LazyLock::new(|| {
                        Regex::new(r#"(?i)\sstyle\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#)
                            .expect("inline style in script")
                    });
                    for attr in INLINE_STYLE.captures_iter(raw) {
                        if let Some(css) = (1..=3).find_map(|i| attr.get(i)) {
                            self.code(css.as_str(), false)?;
                        }
                    }
                }
                let css = self.code(raw, false)?;
                (css != raw).then_some(css)
            } else {
                self.inline(raw, false)?
            };
            if let Some(data) = replace {
                output.push_str(&source[pos..value.start()]);
                output.push_str(&data);
                pos = value.end();
            }
        }
        output.push_str(&source[pos..]);
        Ok(output)
    }
}

pub(super) fn prepare(source: &str, base: Option<&Path>, full: bool) -> Result<Prepared> {
    let images = RefCell::new(Images {
        base,
        full,
        total: source.len() + BOOTSTRAP.len(),
        missing: vec![],
    });
    let mut style = String::new();
    let mut script = String::new();
    let mut inserted = false;
    let html = rewrite_str(
        source,
        RewriteStrSettings {
            element_content_handlers: vec![
                element!("head", |el| {
                    if !inserted {
                        el.prepend(BOOTSTRAP, ContentType::Html);
                        inserted = true;
                    }
                    Ok(())
                }),
                element!("*", |el| {
                    let mut changes = Vec::new();
                    for attr in el.attributes() {
                        let name = attr.name();
                        let raw = attr.value();
                        let updated = match name.as_str() {
                            "style" => Some(images.borrow_mut().code(&raw, false)?),
                            "srcset" => {
                                let mut entries = Vec::new();
                                for entry in raw.split(',') {
                                    let trimmed = entry.trim_start();
                                    let index =
                                        trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
                                    let (path, descriptor) = trimmed.split_at(index);
                                    entries.push(
                                        if let Some(data) =
                                            images.borrow_mut().inline(path, false)?
                                        {
                                            format!("{data}{descriptor}")
                                        } else {
                                            entry.into()
                                        },
                                    );
                                }
                                Some(entries.join(","))
                            }
                            _ => images
                                .borrow_mut()
                                .inline(&raw, el.tag_name() == "img" && name == "src")?,
                        };
                        if let Some(value) = updated
                            && value != raw
                        {
                            changes.push((name, value));
                        }
                    }
                    for (name, value) in changes {
                        el.set_attribute(&name, &value)?;
                    }
                    Ok(())
                }),
                text!("style", |chunk| {
                    style.push_str(chunk.as_str());
                    if chunk.last_in_text_node() {
                        chunk.replace(&images.borrow_mut().code(&style, false)?, ContentType::Html);
                        style.clear();
                    } else {
                        chunk.remove();
                    }
                    Ok(())
                }),
                text!("script", |chunk| {
                    script.push_str(chunk.as_str());
                    if chunk.last_in_text_node() {
                        chunk.replace(&images.borrow_mut().code(&script, true)?, ContentType::Html);
                        script.clear();
                    } else {
                        chunk.remove();
                    }
                    Ok(())
                }),
            ],
            ..Default::default()
        },
    )
    .map_err(|e| Error::invalid(e.to_string()))?;
    let html = if inserted {
        html
    } else {
        let split = if html
            .trim_start()
            .get(..10)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<!doctype "))
        {
            html.find('>').map_or(0, |i| i + 1)
        } else {
            0
        };
        format!("{}{BOOTSTRAP}{}", &html[..split], &html[split..])
    };
    if html.len() > MAX_PAGE {
        return Err(Error::invalid("Rendered page exceeds 25 MiB"));
    }
    Ok(Prepared {
        html,
        missing: images.into_inner().missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn viewport_units_ignore_comments_strings_and_image_data() {
        for page in [
            "<style>main{height:100dvh}</style>",
            "<div style='height:2.5SvB'>",
            "<script>x.style.cssText='height:50vmax'</script>",
            "<script>x.style.height='100vh'</script>",
            "<script>x.innerHTML=`<p style='height:100vh'>`</script>",
            "<script>x.style.setProperty('height', '50lvh')</script>",
        ] {
            assert!(prepare(page, None, false).is_err(), "{page}");
        }
        let page = r#"<!-- <p style="height:1vh"> --><style>/* 20vh */a{content:'2vh';background:url(data:image/png;base64,20vh)}</style><script>let name="1vh"</script>"#;
        let prepared = prepare(page, None, false).expect("valid page");
        assert!(prepared.html.contains("let name="));
    }
    #[test]
    fn inline_verified_local_files_only() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(
            root.join("a b.svg"),
            "<svg xmlns='http://www.w3.org/2000/svg'/>",
        )?;
        let page = r#"<style>main{background:url(a%20b.svg)}</style><script>let src="a b.svg"</script><img src="a b.svg"><img src="missing.png">"#;
        let prepared = prepare(page, Some(root), true).expect("inline");
        assert_eq!(
            prepared.html.matches("data:image/svg+xml;base64,").count(),
            3
        );
        assert_eq!(prepared.missing, ["missing.png"]);
        let snippet = prepare(
            r#"<img src="not-found.png"><img src="https://example.org/chart.png"><img src="//example.org/chart.png">"#,
            None, false,
        ).expect("snippet");
        assert_eq!(snippet.missing, ["not-found.png"]);
        assert!(snippet.html.contains("https://example.org/chart.png"));
        assert!(prepare(page, Some(root), false).is_err());
        fs::write(root.join("a b.svg"), "<file>private</file>")?;
        assert!(prepare(page, Some(root), true).is_err());
        Ok(())
    }
}
