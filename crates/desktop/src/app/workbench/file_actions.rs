use ice_code_server::local::Editor;
use std::{
    io,
    path::{Path, PathBuf},
};

#[cfg(windows)]
pub(super) const REVEAL_LABEL: &str = "Reveal in File Explorer";
#[cfg(not(windows))]
pub(super) const REVEAL_LABEL: &str = "Reveal in file manager";

#[derive(Clone, Debug)]
pub(in crate::app) enum Open {
    Default,
    Reveal,
    Editor(Editor),
}

impl Open {
    pub(super) async fn run(self, path: PathBuf) -> Result<(), String> {
        use crate::app::backend::blocking;

        match self {
            Self::Default => blocking(move || open::that_detached(path)).await,
            Self::Editor(editor) => blocking(move || editor.open(&path)).await,
            #[cfg(windows)]
            Self::Reveal => blocking(move || reveal(&path)).await,
            #[cfg(target_os = "linux")]
            Self::Reveal => reveal(&path).await.map_err(|error| error.to_string()),
        }
    }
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
pub(super) fn parse_link(href: &str) -> Option<(PathBuf, String)> {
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

#[derive(Clone, Debug)]
pub(in crate::app) struct Link {
    pub(super) absolute: PathBuf,
    pub(super) relative: Option<PathBuf>,
    pub(super) position: String,
}

impl Link {
    pub(super) fn resolve(href: &str, root: &Path) -> Option<Self> {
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
