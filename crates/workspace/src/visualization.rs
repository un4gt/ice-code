use pulldown_cmark::{Event, Parser, Tag};
use std::{
    fs,
    io::{self, Read},
    ops::Range,
    path::{Component, Path},
};

pub use ice::visualization::{END, PREFIX, Reference};

pub fn published_directory(userdata: &Path, thread: &str) -> std::path::PathBuf {
    let scope = uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, thread.as_bytes());
    userdata.join("html-renders").join(scope.to_string())
}

pub fn published_name(name: &str) -> bool {
    name.strip_prefix("ice-render-")
        .and_then(|id| id.strip_suffix(".html"))
        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
}

/// Only a standalone Markdown paragraph can mount a visualization.
pub fn documents(source: &str) -> impl Iterator<Item = (Range<usize>, Reference)> + '_ {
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
            let mut reference: Reference = serde_json::from_str(json).ok()?;
            if reference.heights.len() > 24 {
                reference.heights.clear();
            }
            reference.heights.sort_unstable();
            (!reference.path.is_empty()).then_some((span, reference))
        })
}

pub fn references(source: &str) -> impl Iterator<Item = (Range<usize>, String)> + '_ {
    documents(source).map(|(span, reference)| (span, reference.path))
}

const MAX_BYTES: u64 = 2 * 1024 * 1024;

const CONTENT_POLICY: &str = "default-src 'none'; script-src 'unsafe-inline' https://persistent.oaistatic.com; style-src 'unsafe-inline' https://persistent.oaistatic.com; img-src data: blob:; font-src data: https://persistent.oaistatic.com; connect-src https://persistent.oaistatic.com; form-action 'none'; base-uri 'none'";

const PUBLISHED_POLICY: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' https: blob:; style-src 'unsafe-inline' https:; img-src data: blob: https:; font-src data: https:; media-src data: blob: https:; connect-src https:; worker-src blob:; form-action 'none'; base-uri 'none'";

pub fn frame_document(source: &str, published: bool) -> String {
    let policy = if published {
        PUBLISHED_POLICY
    } else {
        CONTENT_POLICY
    };
    let split = if source
        .trim_start()
        .get(..10)
        .is_some_and(|s| s.eq_ignore_ascii_case("<!doctype "))
    {
        source.find('>').map_or(0, |i| i + 1)
    } else {
        0
    };
    format!(
        "{}<meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{policy}\">{}",
        &source[..split],
        &source[split..]
    )
}

/// The browser must never give a generated document the privileges of a local HTML file.
pub fn browser_preview(source: &str, published: bool) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let document = frame_document(source, published);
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
    fn old_markers_and_neighboring_height_estimates() {
        let old = format!(r#"{PREFIX}{{"path":"old.html"}}{END}"#);
        assert_eq!(
            documents(&old).next().expect("old").1.frame_height(640),
            240
        );
        let current = format!(
            r#"{PREFIX}{{"path":"new.html","height":380,"heights":[[728,350],[320,500],[520,310]]}}{END}"#
        );
        let (_, r) = documents(&current).next().expect("current");
        assert_eq!(r.frame_height(415), 500);
        assert_eq!(r.frame_height(520), 310);
        assert_eq!(r.frame_height(990), 350);
    }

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
