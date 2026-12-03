use crate::mcp::tools::{Error, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use lol_html::{RewriteStrSettings, element, html_content::ContentType, rewrite_str};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

const MAX_IMAGE: u64 = 10 * 1024 * 1024;
pub(crate) const MAX_PAGE: usize = 25 * 1024 * 1024;
const THEME: &str = include_str!("theme.css");

fn local_path(src: &str, base: Option<&Path>) -> Option<PathBuf> {
    if src.starts_with("//") || src.starts_with(r"\\") {
        return None;
    }
    if let Ok(url) = url::Url::parse(src) {
        if url.scheme() == "file" {
            return url
                .host_str()
                .is_none()
                .then(|| url.to_file_path().ok())
                .flatten();
        }
        if url.scheme().len() > 1 {
            return None;
        }
    }
    let path = Path::new(src);
    if path.is_absolute() {
        Some(path.into())
    } else {
        base.map(|p| p.join(path))
    }
}

pub(super) fn prepare(source: &str, base: Option<&Path>, full: bool) -> Result<String> {
    let mut total = source.len();
    let mut inserted = false;
    let style = format!("<style>{THEME}</style>");
    let html = rewrite_str(
        source,
        RewriteStrSettings {
            element_content_handlers: vec![
                element!("head", |el| {
                    el.prepend(&style, ContentType::Html);
                    inserted = true;
                    Ok(())
                }),
                element!("img[src]", |el| {
                    let Some(src) = el.get_attribute("src") else {
                        return Ok(());
                    };
                    let Some(path) = local_path(&src, base) else {
                        return Ok(());
                    };
                    if !full {
                        return Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "Inline local images as data URLs in supervised threads",
                        )
                        .into());
                    }
                    if !path.is_file() {
                        return Err(io::Error::other("Local image not found").into());
                    }
                    let mut bytes = Vec::new();
                    fs::File::open(path)?
                        .take(MAX_IMAGE + 1)
                        .read_to_end(&mut bytes)?;
                    if bytes.len() as u64 > MAX_IMAGE {
                        return Err(io::Error::other("Local image exceeds 10 MiB").into());
                    }
                    let mime = image::guess_format(&bytes)?.to_mime_type();
                    let data = STANDARD.encode(bytes);
                    total = total.saturating_add(data.len() + 64);
                    if total > MAX_PAGE {
                        return Err(io::Error::other("Rendered page exceeds 25 MiB").into());
                    }
                    el.set_attribute("src", &format!("data:{mime};base64,{data}"))?;
                    Ok(())
                }),
            ],
            ..Default::default()
        },
    )
    .map_err(|e| Error::invalid(e.to_string()))?;
    if inserted {
        return Ok(html);
    }
    // Preserve the doctype for full documents that omit an explicit head.
    let split = if html
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("<!doctype ")
    {
        html.find('>').map_or(0, |i| i + 1)
    } else {
        0
    };
    Ok(format!("{}{style}{}", &html[..split], &html[split..]))
}
