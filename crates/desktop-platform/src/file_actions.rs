use ice::editors::Editor;
use ice_desktop_i18n as i18n;
use std::{
    io,
    path::{Path, PathBuf},
};

pub fn reveal_label() -> &'static str {
    i18n::workbench().reveal_in_file_manager
}

#[derive(Clone, Debug)]
pub enum Open {
    Default,
    Browser,
    Reveal,
    Editor(Editor),
}

impl Open {
    pub async fn run(self, path: PathBuf) -> Result<(), String> {
        use crate::blocking;

        match self {
            Self::Default => blocking(move || open::that_detached(path)).await,
            Self::Browser => blocking(move || open_html(&path)).await,
            Self::Editor(editor) => blocking(move || editor.open(&path)).await,
            #[cfg(windows)]
            Self::Reveal => blocking(move || reveal(&path)).await,
            #[cfg(target_os = "linux")]
            Self::Reveal => reveal(&path).await.map_err(|error| error.to_string()),
        }
    }
}

pub fn is_html(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
}

fn html_url(path: &Path) -> io::Result<url::Url> {
    if !is_html(path) || !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected an absolute HTML file path",
        ));
    }
    if !path.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected an HTML file",
        ));
    }
    url::Url::from_file_path(path).map_err(|_| io::Error::other("Invalid HTML file path"))
}

// Remote HTML must never run in the authenticated Ice origin or use a path
// supplied by the other machine as a local file name.
#[derive(Clone, Default)]
pub struct BrowserPreviews {
    recent: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<tempfile::TempDir>>>,
}

impl BrowserPreviews {
    pub fn open(&self, bytes: &[u8]) -> io::Result<()> {
        let directory = tempfile::Builder::new().prefix("ice-html-").tempdir()?;
        let path = directory.path().join("index.html");
        std::fs::write(&path, bytes)?;
        open_html(&path)?;
        // Keep the file alive for the external browser and bound disk usage.
        let mut recent = self
            .recent
            .lock()
            .map_err(|_| io::Error::other("Preview storage unavailable"))?;
        recent.push_back(directory);
        if recent.len() > 8 {
            recent.pop_front();
        }
        Ok(())
    }
}

fn open_html(path: &Path) -> io::Result<()> {
    let url = html_url(path)?;
    #[cfg(windows)]
    {
        // A user can associate .html with an editor. Ask for the HTTPS handler
        // and pass the escaped file URL as one argument, without a shell.
        open::with_detached(url.as_str(), default_browser()?)
    }
    #[cfg(target_os = "linux")]
    {
        use std::process::Command;
        if let Ok(result) = Command::new("xdg-settings")
            .args(["get", "default-web-browser"])
            .output()
            && result.status.success()
            && let Ok(desktop) = std::str::from_utf8(&result.stdout)
            && desktop.trim().ends_with(".desktop")
            && !desktop.trim().starts_with('-')
            && Command::new("gtk-launch")
                .arg(desktop.trim())
                .arg(url.as_str())
                .status()
                .is_ok_and(|status| status.success())
        {
            return Ok(());
        }
        open::that_detached(url.as_str())
    }
}

#[cfg(windows)]
fn default_browser() -> io::Result<String> {
    use windows::{
        Win32::UI::Shell::{ASSOCF_IS_PROTOCOL, ASSOCSTR_EXECUTABLE, AssocQueryStringW},
        core::{PWSTR, w},
    };
    let mut buffer = vec![0u16; 32768];
    let mut length = buffer.len() as u32;
    // SAFETY: the output buffer has length UTF-16 units available, including the terminator.
    unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL,
            ASSOCSTR_EXECUTABLE,
            w!("https"),
            w!("open"),
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut length,
        )
    }
    .ok()
    .map_err(io::Error::other)?;
    let browser = buffer
        .get(..length as usize)
        .and_then(|s| s.strip_suffix(&[0]))
        .and_then(|s| String::from_utf16(s).ok())
        .filter(|s| Path::new(s).is_absolute())
        .ok_or_else(|| io::Error::other("Could not resolve the default browser"))?;
    Ok(browser)
}

#[cfg(windows)]
fn reveal(path: &Path) -> io::Result<()> {
    use windows::{
        Win32::{
            System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems},
        },
        core::HSTRING,
    };
    let path = HSTRING::from(path.as_os_str());
    unsafe {
        // This runs on a blocking worker. Balance initialization on this thread.
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(io::Error::other)?;
        let item = ILCreateFromPathW(&path);
        let result = if item.is_null() {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "File Explorer could not locate this path",
            ))
        } else {
            let result = SHOpenFolderAndSelectItems(item, None, 0).map_err(io::Error::other);
            ILFree(Some(item));
            result
        };
        CoUninitialize();
        result
    }
}

#[cfg(target_os = "linux")]
async fn reveal(path: &Path) -> io::Result<()> {
    let uri = url::Url::from_file_path(path)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Expected an absolute path"))?;
    if let Ok(bus) = zbus::Connection::session().await
        && bus
            .call_method(
                Some("org.freedesktop.FileManager1"),
                "/org/freedesktop/FileManager1",
                Some("org.freedesktop.FileManager1"),
                "ShowItems",
                &(vec![uri.as_str()], ""),
            )
            .await
            .is_ok()
    {
        return Ok(());
    }
    open::that_detached(path.parent().unwrap_or(path))
}

/// Return the filesystem path and the display suffix used when copying a location.
pub fn parse_link(href: &str) -> Option<(PathBuf, String)> {
    use regex::Regex;
    use std::sync::LazyLock;
    static POSITION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r":([0-9]+)(?::([0-9]+)|-[0-9]+)?$").expect("position regex"));
    static FRAGMENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^L([0-9]+)(?:C([0-9]+)|-L?[0-9]+)?$").expect("line fragment regex")
    });
    let (raw, hash) = href.split_once('#').unwrap_or((href, ""));
    let decoded = if raw
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
    {
        url::Url::parse(raw)
            .ok()?
            .to_file_path()
            .ok()?
            .into_os_string()
            .into_string()
            .ok()?
    } else {
        percent_encoding::percent_decode_str(raw)
            .decode_utf8()
            .ok()?
            .into_owned()
    };
    // Some agents publish sandbox links and copy the artifacts to the project.
    // Only resolve that project copy. Never grant access to a shared /mnt/data.
    if let Some(relative) = decoded.strip_prefix("sandbox:/mnt/data/") {
        if relative.contains(['\\', ':', '\0'])
            || relative
                .split('/')
                .any(|part| matches!(part, "" | "." | ".."))
        {
            return None;
        }
        return Some((PathBuf::from(relative), String::new()));
    }
    let suffix = POSITION.captures(&decoded);
    let path = suffix
        .as_ref()
        .and_then(|captures| captures.get(0))
        .map_or(decoded.as_str(), |m| &decoded[..m.start()]);
    let path = if cfg!(windows) && path.starts_with('/') && path.as_bytes().get(2) == Some(&b':') {
        &path[1..]
    } else {
        path
    };
    if path.is_empty()
        || path.starts_with("//") && !raw.starts_with("file:")
        || path.contains('\0')
        || (!Path::new(path).is_absolute() && url::Url::parse(path).is_ok())
    {
        return None;
    }
    let position =
        suffix
            .or_else(|| FRAGMENT.captures(hash))
            .map_or_else(String::new, |captures| {
                let line = &captures[1];
                captures.get(2).map_or_else(
                    || format!(":{line}"),
                    |col| format!(":{line}:{}", col.as_str()),
                )
            });
    Some((PathBuf::from(path), position))
}

/// Convert the normalized editor suffix from parse_link to a one-based location.
pub fn location(position: &str) -> Option<(usize, usize)> {
    let mut parts = position.strip_prefix(':')?.split(':');
    let line = parts.next()?.parse::<usize>().ok()?;
    let column = parts
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1);
    Some((line.max(1), column.max(1)))
}

#[derive(Clone, Debug)]
pub struct Link {
    pub absolute: PathBuf,
    pub relative: Option<PathBuf>,
    pub position: String,
}

impl Link {
    pub fn resolve(href: &str, root: &Path) -> Option<Self> {
        use std::path::Component;
        let (path, position) = parse_link(href)?;
        let joined = root.join(path);
        let mut absolute = PathBuf::new();
        for part in joined.components() {
            match part {
                Component::CurDir => {}
                Component::ParentDir => {
                    absolute.pop();
                }
                part => absolute.push(part),
            }
        }
        if !absolute.is_absolute() {
            return None;
        }
        let mut components = absolute.components();
        let within = root.components().all(|base| {
            components.next().is_some_and(|part| {
                part == base
                    || (cfg!(windows) && part.as_os_str().eq_ignore_ascii_case(base.as_os_str()))
            })
        });
        let relative = within.then(|| components.as_path().to_owned());
        Some(Self {
            absolute,
            relative,
            position,
        })
    }
}

#[test]
fn sandbox_links_only_refer_to_project_copies() {
    assert_eq!(
        parse_link("sandbox:/mnt/data/art/%E9%B8%9F%20model.blend"),
        Some((PathBuf::from("art/鸟 model.blend"), String::new()))
    );
    for href in [
        "sandbox:/mnt/data/",
        "sandbox:/mnt/data//tmp/file",
        "sandbox:/mnt/data/../secret",
        "sandbox:/mnt/data/%2e%2e%2fsecret",
        "sandbox:/mnt/data/child%5C..%5Csecret",
        "sandbox:/mnt/data/C:/secret",
        "sandbox:/etc/passwd",
    ] {
        assert!(parse_link(href).is_none(), "{href}");
    }
}

#[test]
fn browser_url_preserves_file_name_and_rejects_other_targets() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    // Compare normal and verbatim URLs without mixing in a Windows 8.3 temp alias.
    let root = ice::workspace::open_directory(temp.path(), temp.path(), false)?;
    let path = root.join("示例 #1 %.HtML");
    std::fs::write(&path, "<p>hello</p>")?;
    let url = html_url(&path)?;
    assert_eq!(url.scheme(), "file");
    assert!(url.fragment().is_none());
    assert_eq!(url.to_file_path().ok().as_ref(), Some(&path));
    assert_eq!(html_url(&path.canonicalize()?)?, url);
    let directory = root.join("folder.htm");
    std::fs::create_dir(&directory)?;
    assert!(html_url(&directory).is_err());
    assert!(!is_html(Path::new("index.html.exe")));
    assert!(html_url(Path::new("https://example.org/index.html")).is_err());
    Ok(())
}
