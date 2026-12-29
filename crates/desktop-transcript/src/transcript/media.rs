use ice::http::{self, Client, Options};
use ice_code_mcp::preview;
use ice_desktop_client::remote::Remote;
use ice_workspace::files::{ThreadImage, image_path};
use std::{
    collections::{HashMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::Duration,
};

use ice_ui::Element;
use iced::{
    ContentFit, Length, Task,
    widget::{container, image, image::Handle},
};

use tokio::{io::AsyncReadExt, sync::Semaphore};
use url::Url;
use uuid::Uuid;

use super::Message;

pub use ice_desktop_client::images::{IMAGE_BYTES, decode_thumbnail, decode_with_bounds};
const MAX_PREVIEW_WIDTH: u32 = 1120;
const MAX_PREVIEW_HEIGHT: u32 = 720;
const MAX_GALLERY_EDGE: u32 = 4096;
const CACHE_BYTE_BUDGET: usize = 64 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 128;

#[derive(Default)]
pub struct Images {
    pub(super) windows: HashMap<super::windowing::BlockId, iced_virtual_list::Window>,
    pub(super) large_tables: super::table::TableCache,
    pub(super) directory: Option<PathBuf>,
    pub(super) diagrams: super::mermaid::Diagrams,
    pub(super) formulas: super::math::Cache,
    pub(super) highlights: super::code::Highlights,
    pub(super) userdata: Option<PathBuf>,
    image_directories: Vec<PathBuf>,
    remote: Option<(Remote, String)>,
    entries: HashMap<String, ImageState>,
    order: VecDeque<String>,
    cached_bytes: usize,
}

pub enum ImageState {
    Deferred,
    Loading(Uuid),
    Ready(Preview),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Preview {
    pub(crate) handle: Handle,
    pub(crate) original: Option<Original>,
}

#[derive(Clone)]
pub struct Original {
    encoded: Arc<Vec<u8>>,
    is_svg: bool,
}

impl std::fmt::Debug for Original {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Original")
            .field("bytes", &self.encoded.len())
            .finish()
    }
}

impl Original {
    pub(crate) async fn decode(self) -> Option<Handle> {
        // A blocking decode can outlive the gallery task when stepping through images.
        static DECODER: Semaphore = Semaphore::const_new(1);
        let permit = DECODER.acquire().await.ok()?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            decode_with_bounds(
                self.encoded.as_slice(),
                self.is_svg,
                MAX_GALLERY_EDGE,
                MAX_GALLERY_EDGE,
                false,
            )
        })
        .await
        .ok()?
        .ok()
    }
}

impl Preview {
    fn cache_bytes(&self) -> usize {
        rgba_bytes(&self.handle) + self.original.as_ref().map_or(0, |o| o.encoded.capacity())
    }
}

pub(super) fn picture(handle: &Handle, width: f32, height: f32) -> Element<'_, Message> {
    container(
        image(handle.clone())
            .width(Length::Shrink)
            .height(Length::Shrink)
            .content_fit(ContentFit::Contain)
            .border_radius(7.0),
    )
    .max_width(width)
    .max_height(height)
    .into()
}

impl Images {
    pub(super) fn cached_bytes(&self) -> usize {
        self.cached_bytes + self.diagrams.bytes() + self.formulas.bytes
    }

    pub(super) fn set_remote(&mut self, remote: Option<&Remote>, thread: &str) {
        let unchanged = match (&self.remote, remote) {
            (Some((previous, id)), Some(next)) => id == thread && previous.same_workspace(next),
            (None, None) => true,
            _ => false,
        };
        if !unchanged {
            self.remote = remote.map(|client| (client.clone(), thread.to_owned()));
            self.entries.clear();
            self.order.clear();
            self.cached_bytes = 0;
        }
    }

    pub(super) fn set_directories(
        &mut self,
        directory: Option<&Path>,
        userdata: Option<&Path>,
        image_directories: Vec<PathBuf>,
    ) -> bool {
        if self.directory.as_deref() == directory
            && self.userdata.as_deref() == userdata
            && self.image_directories == image_directories
        {
            return false;
        }
        self.directory = directory.map(Path::to_path_buf);
        self.userdata = userdata.map(Path::to_path_buf);
        self.image_directories = image_directories;
        self.entries.clear();
        self.diagrams = Default::default();
        self.formulas = Default::default();
        self.highlights = Default::default();
        self.order.clear();
        self.cached_bytes = 0;
        true
    }

    pub(super) fn remote_thread(&self) -> Option<&str> {
        self.remote.as_ref().map(|(_, thread)| thread.as_str())
    }

    pub fn get(&self, source: &str) -> Option<&ImageState> {
        self.entries.get(source)
    }

    pub fn load(&mut self, source: &str, retry: bool) -> Task<Message> {
        match self.entries.get(source) {
            Some(ImageState::Ready(_)) => {
                self.touch(source);
                return Task::none();
            }
            Some(ImageState::Loading(_)) => return Task::none(),
            Some(ImageState::Failed(_) | ImageState::Deferred) if !retry => return Task::none(),
            _ => {}
        }
        let source = source.to_owned();
        let target = source.clone();
        let directory = self.directory.clone();
        let userdata = self.userdata.clone();
        let image_directories = self.image_directories.clone();
        let remote = self.remote.clone();
        if remote.is_some() && !retry && remote_url(source.as_str()).is_some() {
            // Do not let remote Markdown issue unsolicited HTTP requests from the desktop.
            self.entries.insert(source.clone(), ImageState::Deferred);
            self.touch(&source);
            self.evict_over_budget(None);
            return Task::none();
        }
        let request = Uuid::new_v4();
        self.remove_entry(&source);
        self.entries
            .insert(source.clone(), ImageState::Loading(request));
        Task::perform(
            async move {
                load_image(
                    &target,
                    directory.as_deref(),
                    userdata.as_deref(),
                    &image_directories,
                    remote,
                )
                .await
            },
            move |result| Message::ImageLoaded {
                source,
                request,
                result,
            },
        )
    }

    pub(super) fn finish(
        &mut self,
        source: String,
        request: Uuid,
        result: Result<Preview, String>,
    ) -> bool {
        if !matches!(self.entries.get(&source), Some(ImageState::Loading(id)) if *id == request) {
            return false;
        }
        let state = match result {
            Ok(image) => {
                self.cached_bytes = self.cached_bytes.saturating_add(image.cache_bytes());
                ImageState::Ready(image)
            }
            Err(error) => ImageState::Failed(error),
        };
        self.entries.insert(source.clone(), state);
        self.touch(&source);
        self.evict_over_budget(Some(&source));
        true
    }

    pub(super) fn finish_diagram(&mut self, request: Uuid, image: Option<Handle>) -> bool {
        if !self.diagrams.finish(request, image) {
            return false;
        }
        self.evict_over_budget(None);
        true
    }

    pub(super) fn finish_formula(
        &mut self,
        request: Uuid,
        image: Option<super::math::Rendered>,
    ) -> bool {
        if !self.formulas.finish(request, image) {
            return false;
        }
        self.evict_over_budget(None);
        true
    }

    fn touch(&mut self, source: &str) {
        if let Some(pos) = self.order.iter().position(|item| item == source) {
            self.order.remove(pos);
        }
        self.order.push_back(source.to_owned());
    }

    fn remove_entry(&mut self, source: &str) {
        if let Some(ImageState::Ready(preview)) = self.entries.remove(source) {
            self.cached_bytes = self.cached_bytes.saturating_sub(preview.cache_bytes());
        }
        if let Some(pos) = self.order.iter().position(|item| item == source) {
            self.order.remove(pos);
        }
    }

    fn evict_over_budget(&mut self, pinned: Option<&str>) {
        let budget = CACHE_BYTE_BUDGET.saturating_sub(self.diagrams.bytes() + self.formulas.bytes);
        while self.cached_bytes > budget || self.entries.len() > MAX_CACHE_ENTRIES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if Some(oldest.as_str()) == pinned {
                self.order.push_back(oldest);
                break;
            }
            if let Some(ImageState::Ready(preview)) = self.entries.remove(&oldest) {
                self.cached_bytes = self.cached_bytes.saturating_sub(preview.cache_bytes());
            }
        }
    }
}

pub fn rgba_bytes(handle: &Handle) -> usize {
    match handle {
        Handle::Rgba { width, height, .. } => (*width as usize)
            .saturating_mul(*height as usize)
            .saturating_mul(4),
        _ => 0,
    }
}

pub fn file_link_path(link: &str) -> Option<PathBuf> {
    super::super::file_actions::parse_link(link).map(|(path, _)| path)
}

// A Windows client cannot convert a WSL file URL with Url::to_file_path.
// Accept the Unix form for link detection and remote requests only.
fn remote_file_path(source: &str) -> Option<PathBuf> {
    file_link_path(source).or_else(|| {
        let raw = source.strip_prefix("file://")?;
        if !raw.starts_with('/') || raw.starts_with("//") {
            return None;
        }
        file_link_path(raw)
    })
}

fn image_source_path(source: &str) -> Option<PathBuf> {
    remote_url(source)
        .map(|url| PathBuf::from(url.path()))
        .or_else(|| remote_file_path(source))
}

pub(super) fn image_link(source: &str) -> bool {
    image_source_path(source).as_deref().is_some_and(image_path)
}

pub(super) fn image_name(source: &str) -> String {
    image_source_path(source)
        .as_deref()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map_or_else(|| "Image".to_owned(), str::to_owned)
}

pub(super) fn remote_url(source: &str) -> Option<Url> {
    Url::parse(source)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

async fn load_image(
    source: &str,
    directory: Option<&Path>,
    userdata: Option<&Path>,
    image_directories: &[PathBuf],
    remote: Option<(Remote, String)>,
) -> Result<Preview, String> {
    static LOADERS: Semaphore = Semaphore::const_new(4);
    let _permit = LOADERS.acquire().await.map_err(|error| error.to_string())?;
    if let Some(data) = source.strip_prefix("data:image/") {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let (kind, encoded) = data.split_once(',').ok_or("Invalid inline image")?;
        if encoded.len() > IMAGE_BYTES * 2 {
            return Err("Image is too large".into());
        }
        let bytes = if kind.ends_with(";base64") {
            STANDARD
                .decode(encoded.split('#').next().unwrap_or_default())
                .map_err(|e| e.to_string())?
        } else {
            percent_encoding::percent_decode_str(encoded).collect()
        };
        let svg = kind.starts_with("svg+xml");
        return tokio::task::spawn_blocking(move || {
            decode_with_bounds(bytes, svg, MAX_GALLERY_EDGE, MAX_GALLERY_EDGE, false).map(
                |handle| Preview {
                    handle,
                    original: None,
                },
            )
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    let (bytes, is_svg) = match (remote_url(source), remote) {
        (Some(url), _) => download(url).await?,
        (None, Some((client, thread))) => {
            let path = remote_file_path(source).ok_or("Invalid remote image path")?;
            let svg = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"));
            let bytes = client
                .workspace_image(&thread, &path.to_string_lossy())
                .await
                .map_err(|error| error.to_string())?;
            (bytes, svg)
        }
        (None, None) => load_file(source, directory, userdata, image_directories)
            .await
            .map_err(|error| error.to_string())?,
    };
    tokio::task::spawn_blocking(move || decode(bytes, is_svg))
        .await
        .map_err(|error| error.to_string())?
}

async fn download(url: Url) -> Result<(Vec<u8>, bool), String> {
    static CLIENT: LazyLock<io::Result<Client>> = LazyLock::new(|| {
        Client::new(Options {
            use_env_proxy: true,
            follow_redirects: true,
            connect_timeout: Some(Duration::from_secs(6)),
            timeout: Some(Duration::from_secs(20)),
            ..Options::default()
        })
    });
    let client = CLIENT.as_ref().map_err(ToString::to_string)?;
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(http::Response::error_for_status)
        .map_err(|error| error.to_string())?;
    let is_svg = Path::new(response.url().path())
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
        || response
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("image/svg+xml"));
    if response
        .content_length()
        .is_some_and(|len| len > IMAGE_BYTES as u64)
    {
        return Err("The image exceeds 16 MiB".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if chunk.len() > IMAGE_BYTES - bytes.len() {
            return Err("The image exceeds 16 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((bytes, is_svg))
}

async fn load_file(
    source: &str,
    directory: Option<&Path>,
    userdata: Option<&Path>,
    image_directories: &[PathBuf],
) -> io::Result<(Vec<u8>, bool)> {
    let path = file_link_path(source).ok_or_else(|| io::Error::other("Invalid image path"))?;
    let unavailable = || io::Error::other("The image is unavailable in this workspace");
    if let Some(image) = ThreadImage::resolve(image_directories, &path) {
        let file = tokio::task::spawn_blocking(move || image.open())
            .await
            .map_err(io::Error::other)??;
        return read_image(tokio::fs::File::from_std(file), &path).await;
    }
    // preview_snapshot returns an absolute path outside the checkout. Accept
    // only the exact generated file under this local session's data directory.
    let resolved = if path.is_absolute()
        && let Some(userdata) = userdata
        && let Some(id) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| Uuid::try_parse(stem).ok())
        && path == preview::screenshot_path(&preview::screenshot_directory(userdata), id)
    {
        let root = tokio::fs::canonicalize(userdata).await?;
        let resolved = tokio::fs::canonicalize(&path).await?;
        if resolved != preview::screenshot_path(&preview::screenshot_directory(&root), id) {
            return Err(unavailable());
        }
        resolved
    } else {
        let directory =
            directory.ok_or_else(|| io::Error::other("The image has no workspace directory"))?;
        let root = tokio::fs::canonicalize(directory).await?;
        let resolved = tokio::fs::canonicalize(root.join(&path)).await?;
        if !resolved.starts_with(&root) {
            if !image_path(&path) {
                return Err(unavailable());
            }
            let project = ice_workspace::files::DesktopFiles(directory.to_owned());
            let file = tokio::task::spawn_blocking(move || project.open_mbx_output(&path))
                .await
                .map_err(io::Error::other)?
                .map_err(|_| unavailable())?;
            return read_image(tokio::fs::File::from_std(file), &resolved).await;
        }
        resolved
    };
    if !tokio::fs::metadata(&resolved).await?.is_file() {
        return Err(unavailable());
    }
    read_image(tokio::fs::File::open(&resolved).await?, &resolved).await
}

async fn read_image(file: tokio::fs::File, path: &Path) -> io::Result<(Vec<u8>, bool)> {
    let is_svg = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
    let mut bytes = Vec::new();
    file.take(IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > IMAGE_BYTES {
        return Err(io::Error::other("The image exceeds 16 MiB"));
    }
    Ok((bytes, is_svg))
}

fn decode(bytes: Vec<u8>, is_svg: bool) -> Result<Preview, String> {
    let handle = decode_with_bounds(&bytes, is_svg, MAX_PREVIEW_WIDTH, MAX_PREVIEW_HEIGHT, false)?;
    // Only a preview that reached a size limit can have lost detail. Retain the
    // encoded source in the same LRU so opening it never re-fetches a remote URL.
    let at_limit = matches!(handle, Handle::Rgba { width, height, .. }
        if width == MAX_PREVIEW_WIDTH || height == MAX_PREVIEW_HEIGHT);
    let original = at_limit.then(|| Original {
        encoded: Arc::new(bytes),
        is_svg,
    });
    Ok(Preview { handle, original })
}

#[cfg(test)]
mod tests {
    use iced::{
        Font, Pixels, Rectangle, Renderer, Size,
        advanced::{
            layout::{Layout, Limits},
            mouse,
            renderer::{self, Headless, Renderer as _},
            widget::Tree,
        },
        widget::markdown,
    };
    use std::io::Cursor;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    use super::*;
    use crate::style::Appearance;

    const COLOR: [u8; 4] = [182, 32, 57, 255];

    fn png() -> ::image::ImageResult<Vec<u8>> {
        let image = ::image::RgbaImage::from_pixel(44, 32, ::image::Rgba(COLOR));
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, ::image::ImageFormat::Png)?;
        Ok(bytes.into_inner())
    }

    #[tokio::test]
    async fn provider_image_is_available_only_until_the_conversation_changes()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let root = ice::workspace::open_directory(temp.path(), temp.path(), false)?;
        let project = root.join("project");
        let directory = root.join("conversation");
        std::fs::create_dir(&project)?;
        std::fs::create_dir(&directory)?;
        let path = directory.join("my image.png");
        std::fs::write(&path, png()?)?;
        let url = Url::from_file_path(path).map_err(|_| "invalid image URL")?;
        let source = url.as_str();
        let mut images = Images::default();
        images.set_directories(Some(&project), None, vec![directory]);
        let preview = load_image(
            source,
            Some(&project),
            None,
            &images.image_directories,
            None,
        )
        .await?;
        assert_eq!(preview.cache_bytes(), 44 * 32 * 4);
        assert!(preview.original.is_none());
        images
            .entries
            .insert(source.into(), ImageState::Ready(preview));
        images.set_directories(Some(&project), None, vec![root.join("other")]);
        assert!(images.get(source).is_none());
        assert!(
            load_file(source, Some(&project), None, &images.image_directories)
                .await
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn unix_image_urls_are_recognized_for_remote_conversations() {
        let url = "file:///home/user/concept%20art.png";
        assert!(image_link(url));
        assert_eq!(image_name(url), "concept art.png");
        assert_eq!(
            remote_file_path(url).as_deref(),
            Some(Path::new("/home/user/concept art.png"))
        );
        #[cfg(windows)]
        assert!(file_link_path(url).is_none());
    }

    #[tokio::test]
    async fn local_markdown_image_paints_pixels_in_the_conversation()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("asset image.png");
        std::fs::write(&path, png()?)?;
        let source = "asset%20image.png";
        let file_url = Url::from_file_path(&path).map_err(|_| "invalid fixture file URL")?;
        assert!(image_link(file_url.as_str()));
        assert_eq!(
            file_link_path(file_url.as_str()).as_deref(),
            Some(path.as_path())
        );
        let preview = load_image(source, Some(directory.path()), None, &[], None).await?;
        let document = markdown::Content::parse(&format!("![Local image]({source})"));
        assert!(document.images().contains(source));
        let mut images = Images::default();
        images
            .entries
            .insert(source.into(), ImageState::Ready(preview));
        let appearance = Appearance::Light;
        let colors = appearance.colors();
        let code = Default::default();
        let selection = Default::default();
        let workspace = ice::orchestration::Workspace::default();
        let mut element = super::super::prose::view(
            document.items(),
            Uuid::nil(),
            super::super::prose::Context {
                colors,
                typography: Default::default(),
                wrap_overrides: &code,
                images: &images,
                selection: &selection,
                workspace: &workspace,
                environment_id: None,
                prompt_skills: None,
                formulas: &[],
                streaming_source: None,
                tables: Default::default(),
            },
        );
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
                .await
                .ok_or("tiny-skia renderer")?;
        let size = Size::new(96, 72);
        let viewport = Rectangle::with_size(Size::new(size.width as f32, size.height as f32));
        let mut tree = Tree::new(element.as_widget());
        let widget = element.as_widget_mut();
        let node = widget.layout(
            &mut tree,
            &renderer,
            &Limits::new(Size::ZERO, viewport.size()),
        );
        renderer.reset(viewport);
        widget.draw(
            &tree,
            &mut renderer,
            &appearance.theme(),
            &renderer::Style {
                text_color: colors.text,
            },
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &viewport,
        );
        let pixels = renderer.screenshot(size, 1.0, colors.background);
        assert!(pixels.as_chunks::<4>().0.contains(&COLOR));
        Ok(())
    }

    #[tokio::test]
    async fn markdown_images_only_follow_the_current_checkouts_mbx_target()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::fs;

        #[cfg(unix)]
        let link = std::os::unix::fs::symlink;
        #[cfg(windows)]
        fn link(src: &Path, dst: PathBuf) -> io::Result<()> {
            // A directory junction works even without Windows Developer Mode.
            let result = std::process::Command::new("cmd")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(dst)
                .arg(src)
                .output()?;
            if !result.status.success() {
                return Err(io::Error::other(
                    String::from_utf8_lossy(&result.stderr).into_owned(),
                ));
            }
            Ok(())
        }

        let temp = tempfile::tempdir()?;
        let root = ice::workspace::open_directory(temp.path(), temp.path(), false)?;
        let project = root.join("workspace");
        let other = root.join("other");
        let key = blake3::hash(project.to_string_lossy().as_bytes()).to_hex();
        let cache = root.join("targets").join("v1").join(key.as_str());
        fs::create_dir_all(cache.join("ui"))?;
        fs::write(cache.join(".rustc_info.json"), "{}")?;
        fs::write(cache.join("ui/preview.png"), png()?)?;
        for checkout in [&project, &other] {
            fs::create_dir(checkout)?;
            fs::write(checkout.join("Cargo.toml"), "[workspace]")?;
            link(&cache, checkout.join("target"))?;
        }
        fs::write(other.join("outside.png"), png()?)?;
        link(&other, cache.join("nested"))?;

        let source = "target/ui/preview.png";
        let url = Url::from_file_path(project.join(source)).map_err(|_| "invalid fixture URL")?;
        for href in [source, url.as_str()] {
            let image = load_image(href, Some(&project), None, &[], None).await?;
            assert_eq!(image.cache_bytes(), 44 * 32 * 4);
        }
        assert!(load_file(source, Some(&other), None, &[]).await.is_err());
        for outside in [
            cache.join("ui/preview.png"),
            "target/nested/outside.png".into(),
            "target/ui/../ui/preview.png".into(),
        ] {
            assert!(
                load_file(&outside.to_string_lossy(), Some(&project), None, &[])
                    .await
                    .is_err()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn markdown_accepts_saved_preview_screenshots_only_from_the_local_session()
    -> Result<(), Box<dyn std::error::Error>> {
        let workspace = tempfile::tempdir()?;
        let userdata = tempfile::tempdir()?;
        let root = preview::screenshot_directory(userdata.path());
        std::fs::create_dir(&root)?;
        let id = Uuid::new_v4();
        let screenshot = preview::screenshot_path(&root, id);
        let bytes = png()?;
        std::fs::write(&screenshot, &bytes)?;
        let source = screenshot.to_string_lossy().replace('\\', "/");
        let document = markdown::Content::parse(&format!("![Example Domain]({source})"));
        let source = document.images().iter().next().ok_or("missing image")?;
        let project = Some(workspace.path());
        let local = Some(userdata.path());
        let preview = load_image(source, project, local, &[], None).await?;
        assert_eq!(preview.cache_bytes(), 44 * 32 * 4);
        assert!(load_image(source, project, None, &[], None).await.is_err());

        for outside in [
            root.join("other.png"),
            preview::screenshot_path(userdata.path(), id),
        ] {
            std::fs::write(&outside, &bytes)?;
            assert!(
                load_file(&outside.to_string_lossy(), project, local, &[])
                    .await
                    .is_err()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn downloads_an_image_even_when_its_url_has_no_extension()
    -> Result<(), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let png = png()?;
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await?;
            let mut socket = BufReader::new(socket);
            let mut line = String::new();
            loop {
                line.clear();
                if socket.read_line(&mut line).await? == 0 || line == "\r\n" {
                    break;
                }
            }
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                png.len()
            );
            let mut socket = socket.into_inner();
            socket.write_all(headers.as_bytes()).await?;
            socket.write_all(&png).await
        });
        let result = load_image(
            &format!("http://{address}/photo?size=44"),
            None,
            None,
            &[],
            None,
        )
        .await;
        if result.is_err() {
            server.abort();
        }
        let preview = result?;
        server.await??;
        assert!(matches!(
            preview.handle,
            Handle::Rgba {
                width: 44,
                height: 32,
                ..
            }
        ));
        Ok(())
    }

    #[tokio::test]
    async fn gallery_requests_detail_only_for_the_visible_preview()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::gallery::{Event, Gallery, Item, Origin, Selection, Source};
        use ice_ui::test_interface::Interface;
        use iced::{Point, futures::StreamExt, widget::Space, window};

        let mut encoded = Vec::new();
        ::image::RgbImage::new(2400, 1600)
            .write_to(&mut Cursor::new(&mut encoded), ::image::ImageFormat::Png)?;
        let encoded_size = encoded.capacity();
        let preview = decode(encoded, false).map_err(io::Error::other)?;
        match preview.handle {
            Handle::Rgba { width, height, .. } => {
                assert!(width <= MAX_PREVIEW_WIDTH && height <= MAX_PREVIEW_HEIGHT);
                assert_eq!((width, height), (1080, 720));
            }
            _ => return Err("expected rgba handle".into()),
        }
        assert_eq!(preview.cache_bytes(), 1080 * 720 * 4 + encoded_size);
        let id = preview.handle.id();
        let markdown = ImageState::Ready(preview);
        let selection = Selection {
            items: ["first.png", "second.png"]
                .map(|name| Item {
                    name: name.into(),
                    source: Source::Markdown(name.into()),
                })
                .into(),
            index: 0,
        };
        let (mut gallery, _) = Gallery::open(selection, Origin::Main);
        gallery.backdrop(gallery.request, None);
        let size = Size::new(1440., 960.);
        let mut ui = Interface::new(size).await?;
        let mut redraw = |gallery: &Gallery| {
            let view = Gallery::overlay(
                Some(gallery),
                Space::new().into(),
                Some(&markdown),
                size,
                |event| event,
            );
            let event =
                iced::Event::Window(window::Event::RedrawRequested(iced::time::Instant::now()));
            ui.prepare(view, Some((event, Point::ORIGIN))).1
        };
        let messages = redraw(&gallery);
        let [Event::LoadDetail(key, original)] = messages.as_slice() else {
            return Err("expected a gallery detail request".into());
        };
        assert_eq!(*key, id);
        let task = gallery.load_detail(id, original.clone());
        let mut stream = iced_runtime::task::into_stream(task).ok_or("missing detail task")?;
        assert!(redraw(&gallery).is_empty());
        let Some(iced_runtime::Action::Output(Event::DetailLoaded(key, Some(handle)))) =
            stream.next().await
        else {
            return Err("missing gallery detail".into());
        };
        assert_eq!(key, id);
        assert!(matches!(
            handle,
            Handle::Rgba {
                width: 2400,
                height: 1600,
                ..
            }
        ));
        gallery.detail_loaded(key, Some(handle));
        assert!(redraw(&gallery).is_empty());

        let queued = gallery.load_detail(id, original.clone());
        gallery.step(true);
        let mut stream = iced_runtime::task::into_stream(queued).ok_or("missing queued task")?;
        assert!(stream.next().await.is_none());
        Ok(())
    }

    #[test]
    fn preview_cache_evicts_over_byte_budget() {
        let mut cache = Images::default();
        // Each 1024x1024 RGBA image is 4 MiB; inserting 20 images (80 MiB) must stay <= 64 MiB.
        for index in 0..20 {
            let key = format!("img-{index}");
            let request = Uuid::new_v4();
            cache
                .entries
                .insert(key.clone(), ImageState::Loading(request));
            let big = Handle::from_rgba(1024, 1024, vec![0; 1024 * 1024 * 4]);
            assert!(cache.finish(
                key,
                request,
                Ok(Preview {
                    handle: big,
                    original: None
                })
            ));
        }
        assert!(cache.cached_bytes <= CACHE_BYTE_BUDGET);
        assert!(cache.get("img-0").is_none());
        assert!(matches!(cache.get("img-19"), Some(ImageState::Ready(_))));
    }
}
