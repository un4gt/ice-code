use std::{
    collections::HashMap,
    io::{self, Cursor},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};

use iced::{
    ContentFit, Element, Length, Task,
    widget::{container, image, image::Handle},
};
use resvg::{tiny_skia, usvg};
use tokio::{io::AsyncReadExt, sync::Semaphore};
use url::Url;
use uuid::Uuid;

use super::Message;

const IMAGE_BYTES: usize = 16 * 1024 * 1024;
const PREVIEW_PIXELS: u32 = 2048;

#[derive(Default)]
pub(in crate::app::workbench) struct Images {
    directory: Option<PathBuf>,
    entries: HashMap<String, ImageState>,
}

pub(in crate::app::workbench) enum ImageState {
    Loading(Uuid),
    Ready(Handle),
    Failed(String),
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
    pub(super) fn set_directory(&mut self, directory: Option<&Path>) -> bool {
        if self.directory.as_deref() == directory {
            return false;
        }
        self.directory = directory.map(Path::to_path_buf);
        self.entries.clear();
        true
    }

    pub(in crate::app::workbench) fn get(&self, source: &str) -> Option<&ImageState> {
        self.entries.get(source)
    }

    pub(in crate::app::workbench) fn load(&mut self, source: &str, retry: bool) -> Task<Message> {
        match self.entries.get(source) {
            Some(ImageState::Loading(_) | ImageState::Ready(_)) => return Task::none(),
            Some(ImageState::Failed(_)) if !retry => return Task::none(),
            _ => {}
        }
        let source = source.to_owned();
        let target = source.clone();
        let directory = self.directory.clone();
        let request = Uuid::new_v4();
        self.entries
            .insert(source.clone(), ImageState::Loading(request));
        Task::perform(
            async move { load_image(&target, directory.as_deref()).await },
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
        result: Result<Handle, String>,
    ) -> bool {
        if !matches!(self.entries.get(&source), Some(ImageState::Loading(id)) if *id == request) {
            return false;
        }
        self.entries.insert(
            source,
            match result {
                Ok(image) => ImageState::Ready(image),
                Err(error) => ImageState::Failed(error),
            },
        );
        true
    }
}

pub(in crate::app::workbench) fn file_link_path(link: &str) -> Option<PathBuf> {
    if let Ok(url) = Url::parse(link)
        && url.scheme() == "file"
    {
        return url.to_file_path().ok();
    }
    let source = link.split('#').next().unwrap_or(link);
    let decoded = percent_encoding::percent_decode_str(source)
        .decode_utf8()
        .ok()?;
    let mut path = decoded.as_ref();
    for _ in 0..2 {
        if let Some((base, suffix)) = path.rsplit_once(':')
            && !base.is_empty()
            && suffix.parse::<u32>().is_ok()
        {
            path = base;
        }
    }
    if cfg!(windows) && path.starts_with('/') && path.as_bytes().get(2) == Some(&b':') {
        path = &path[1..];
    }
    (!path.is_empty()).then(|| PathBuf::from(path))
}

pub(super) fn image_link(source: &str) -> bool {
    let path = remote_url(source)
        .map(|url| PathBuf::from(url.path()))
        .or_else(|| file_link_path(source));
    path.as_deref()
        .and_then(Path::extension)
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "bmp" | "gif" | "ico" | "jpg" | "jpeg" | "png" | "svg" | "webp"
            )
        })
}

pub(super) fn image_name(source: &str) -> String {
    let path = remote_url(source)
        .map(|url| PathBuf::from(url.path()))
        .or_else(|| file_link_path(source));
    path.as_deref()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map_or_else(|| "Image".to_owned(), str::to_owned)
}

fn remote_url(source: &str) -> Option<Url> {
    Url::parse(source)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

async fn load_image(source: &str, directory: Option<&Path>) -> Result<Handle, String> {
    static LOADERS: Semaphore = Semaphore::const_new(4);
    let _permit = LOADERS.acquire().await.map_err(|error| error.to_string())?;
    let (bytes, is_svg) = match remote_url(source) {
        Some(url) => download(url).await?,
        None => load_file(source, directory)
            .await
            .map_err(|error| error.to_string())?,
    };
    tokio::task::spawn_blocking(move || decode(bytes, is_svg))
        .await
        .map_err(|error| error.to_string())?
}

async fn download(url: Url) -> Result<(Vec<u8>, bool), String> {
    static CLIENT: LazyLock<Result<reqwest::Client, reqwest::Error>> = LazyLock::new(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .timeout(Duration::from_secs(20))
            .build()
    });
    let client = CLIENT.as_ref().map_err(ToString::to_string)?;
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| error.without_url().to_string())?;
    let is_svg = Path::new(response.url().path())
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
        || response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("image/svg+xml"));
    if response
        .content_length()
        .is_some_and(|len| len > IMAGE_BYTES as u64)
    {
        return Err("The image exceeds 16 MiB".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| error.without_url().to_string())?
    {
        if chunk.len() > IMAGE_BYTES - bytes.len() {
            return Err("The image exceeds 16 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok((bytes, is_svg))
}

async fn load_file(source: &str, directory: Option<&Path>) -> io::Result<(Vec<u8>, bool)> {
    let directory =
        directory.ok_or_else(|| io::Error::other("The image has no workspace directory"))?;
    let path = file_link_path(source).ok_or_else(|| io::Error::other("Invalid image path"))?;
    let directory = tokio::fs::canonicalize(directory).await?;
    let path = tokio::fs::canonicalize(directory.join(path)).await?;
    if !path.starts_with(&directory) || !tokio::fs::metadata(&path).await?.is_file() {
        return Err(io::Error::other(
            "The image is unavailable in this workspace",
        ));
    }
    let is_svg = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
    let file = tokio::fs::File::open(path).await?;
    let mut bytes = Vec::new();
    file.take(IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() > IMAGE_BYTES {
        return Err(io::Error::other("The image exceeds 16 MiB"));
    }
    Ok((bytes, is_svg))
}

fn decode(bytes: Vec<u8>, is_svg: bool) -> Result<Handle, String> {
    if is_svg {
        return decode_svg(&bytes);
    }
    let mut reader = ::image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| error.to_string())?;
    let mut limits = ::image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|error| error.to_string())?;
    let image = if image.width().max(image.height()) > PREVIEW_PIXELS {
        image.thumbnail(PREVIEW_PIXELS, PREVIEW_PIXELS)
    } else {
        image
    };
    Ok(Handle::from_rgba(
        image.width(),
        image.height(),
        image.into_rgba8().into_raw(),
    ))
}

fn decode_svg(bytes: &[u8]) -> Result<Handle, String> {
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, _, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(bytes, &options).map_err(|error| error.to_string())?;
    let size = tree.size();
    let scale = (PREVIEW_PIXELS as f32 / size.width().max(size.height())).min(1.0);
    let width = (size.width() * scale).ceil().max(1.0) as u32;
    let height = (size.height() * scale).ceil().max(1.0) as u32;
    let mut pixmap =
        tiny_skia::Pixmap::new(width, height).ok_or("Could not allocate SVG preview")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let pixel = pixel.demultiply();
            [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
        })
        .collect::<Vec<_>>();
    Ok(Handle::from_rgba(width, height, rgba))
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
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    use super::*;
    use crate::app::style::Appearance;

    const COLOR: [u8; 4] = [182, 32, 57, 255];

    fn png() -> ::image::ImageResult<Vec<u8>> {
        let image = ::image::RgbaImage::from_pixel(44, 32, ::image::Rgba(COLOR));
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, ::image::ImageFormat::Png)?;
        Ok(bytes.into_inner())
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
        let handle = load_image(source, Some(directory.path())).await?;
        let document = markdown::Content::parse(&format!("![Local image]({source})"));
        assert!(document.images().contains(source));
        let mut images = Images::default();
        images
            .entries
            .insert(source.into(), ImageState::Ready(handle));
        let appearance = Appearance::Light;
        let colors = appearance.colors();
        let code = Default::default();
        let mut element = super::super::prose::view(
            document.items(),
            Uuid::nil(),
            colors,
            Default::default(),
            &code,
            &images,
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
        let result = load_image(&format!("http://{address}/photo?size=44"), None).await;
        if result.is_err() {
            server.abort();
        }
        let handle = result?;
        server.await??;
        assert!(matches!(
            handle,
            Handle::Rgba {
                width: 44,
                height: 32,
                ..
            }
        ));
        Ok(())
    }
}
