use pulldown_cmark::{Event, Parser, Tag};
use serde::Deserialize;
use std::{
    fs,
    io::{self, Read},
    ops::Range,
    path::{Component, Path},
};

pub const PREFIX: &str = "\u{e200}visualize\u{e202}";
pub const END: char = '\u{e201}';

pub fn published_directory(userdata: &Path, thread: &str) -> std::path::PathBuf {
    let scope = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, thread.as_bytes());
    userdata.join("html-renders").join(scope.to_string())
}

pub fn published_name(name: &str) -> bool {
    name.strip_prefix("ice-render-")
        .and_then(|id| id.strip_suffix(".html"))
        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
}

#[derive(Deserialize)]
struct Reference {
    path: String,
}

/// Only a standalone Markdown paragraph can mount a visualization.
pub fn references(source: &str) -> impl Iterator<Item = (Range<usize>, String)> + '_ {
    Parser::new(source)
        .into_offset_iter()
        .filter_map(|(event, span)| {
            if !matches!(event, Event::Start(Tag::Paragraph)) {
                return None;
            }
            let json = source[span.clone()]
                .trim()
                .strip_prefix(PREFIX)?
                .strip_suffix(END)?;
            let reference: Reference = serde_json::from_str(json).ok()?;
            (!reference.path.is_empty()).then_some((span, reference.path))
        })
}

const MAX_BYTES: u64 = 2 * 1024 * 1024;

const CONTENT_POLICY: &str = "default-src 'none'; script-src 'unsafe-inline' https://persistent.oaistatic.com; style-src 'unsafe-inline' https://persistent.oaistatic.com; img-src data: blob:; font-src data: https://persistent.oaistatic.com; connect-src https://persistent.oaistatic.com; form-action 'none'; base-uri 'none'";

pub(crate) fn frame_document(source: &str) -> String {
    format!(
        "<meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{CONTENT_POLICY}\">{source}"
    )
}

/// The browser must never give a generated document the privileges of a local HTML file.
pub fn browser_preview(source: &str) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let document = frame_document(source);
    format!(
        r#"<!doctype html><meta charset="utf-8"><title>Visualization</title><style>html,body,iframe{{margin:0;width:100%;height:100%;border:0;display:block}}</style><iframe title="Visualization" sandbox="allow-scripts" referrerpolicy="no-referrer" src="data:text/html;charset=utf-8;base64,{}"></iframe>"#,
        STANDARD.encode(document)
    )
}

pub fn read(root: &Path, path: &Path) -> io::Result<String> {
    let denied = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Visualization must reference a workspace HTML file",
        )
    };
    let relative = path.strip_prefix(root).unwrap_or(path);
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        || !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
    {
        return Err(denied());
    }
    #[cfg(windows)]
    if relative.to_string_lossy().contains(':') {
        return Err(denied());
    }
    let root = root.canonicalize()?;
    let file = root.join(relative).canonicalize()?;
    if !file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
    {
        return Err(denied());
    }
    // Cargo build caches can mount target/ outside the checkout. Only accept a
    // path through that mount, and check its resolved destination again.
    if !file.starts_with(&root) {
        let target = root.join("target");
        if !relative.starts_with("target")
            || !root.join("Cargo.toml").is_file()
            || !target.join(".rustc_info.json").is_file()
            || !file.starts_with(target.canonicalize()?)
        {
            return Err(denied());
        }
    }
    let meta = file.metadata()?;
    let limit = if path.to_str().is_some_and(published_name) {
        25 * 1024 * 1024
    } else {
        MAX_BYTES
    };
    if !meta.is_file() || meta.len() > limit {
        return Err(io::Error::other(
            "Expected an HTML file within the size limit",
        ));
    }
    let mut source = String::new();
    fs::File::open(file)?
        .take(limit + 1)
        .read_to_string(&mut source)?;
    if source.len() as u64 > limit {
        return Err(io::Error::other("Visualization exceeds the size limit"));
    }
    Ok(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_html_and_linked_cargo_output_stay_inside_their_own_roots() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let workspace = temp.path().join("project");
        let cache = temp.path().join("build-cache");
        let outside = temp.path().join("outside");
        for directory in [&workspace, &cache, &outside] {
            fs::create_dir(directory)?;
        }
        fs::write(workspace.join("Cargo.toml"), "[workspace]")?;
        fs::write(cache.join(".rustc_info.json"), "{}")?;
        fs::write(cache.join("report.html"), "<h1>Chart</h1>")?;
        fs::write(outside.join("other.html"), "outside")?;
        #[cfg(unix)]
        let link = std::os::unix::fs::symlink;
        #[cfg(windows)]
        fn link(src: &Path, dst: std::path::PathBuf) -> io::Result<()> {
            let status = std::process::Command::new("cmd")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(dst)
                .arg(src)
                .output()?;
            if status.status.success() {
                Ok(())
            } else {
                Err(io::Error::other("Could not create fixture junction"))
            }
        }
        link(&cache, workspace.join("target"))?;
        link(&outside, cache.join("nested"))?;
        assert_eq!(
            read(&workspace, &workspace.join("target/report.html"))?,
            "<h1>Chart</h1>"
        );
        for path in [
            outside.join("other.html"),
            "target/nested/other.html".into(),
            "../outside/other.html".into(),
        ] {
            assert_eq!(
                read(&workspace, &path).expect_err("outside HTML").kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        Ok(())
    }
}
