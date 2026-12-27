use iced::widget::image::Handle;
use resvg::{tiny_skia, usvg};
use std::{
    io::Cursor,
    path::Path,
    sync::{Arc, LazyLock},
};
pub const IMAGE_BYTES: usize = 16 * 1024 * 1024;
pub fn decode_thumbnail(
    path: &Path,
    max_width: u32,
    max_height: u32,
    cover_square: bool,
) -> Result<Handle, String> {
    use std::io::Read as _;

    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("Image file is unavailable".into());
    }
    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > IMAGE_BYTES {
        return Err("The image exceeds 16 MiB".into());
    }
    let is_svg = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
    decode_with_bounds(bytes, is_svg, max_width, max_height, cover_square)
}

pub fn decode_with_bounds(
    bytes: impl AsRef<[u8]>,
    is_svg: bool,
    max_width: u32,
    max_height: u32,
    cover_square: bool,
) -> Result<Handle, String> {
    let bytes = bytes.as_ref();
    if is_svg {
        return decode_svg(bytes, max_width, max_height, None);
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
    let image = if cover_square {
        image.resize_to_fill(
            max_width,
            max_height,
            ::image::imageops::FilterType::Triangle,
        )
    } else if image.width() > max_width || image.height() > max_height {
        image.thumbnail(max_width, max_height)
    } else {
        image
    };
    Ok(Handle::from_rgba(
        image.width(),
        image.height(),
        image.into_rgba8().into_raw(),
    ))
}

pub fn decode_diagram_svg(svg: &str, dark: bool) -> Result<Handle, String> {
    let background = if dark {
        tiny_skia::Color::from_rgba8(31, 33, 38, 255)
    } else {
        tiny_skia::Color::WHITE
    };
    decode_svg(svg.as_bytes(), 1120, 720, Some(background))
}

fn diagram_fonts() -> Result<Arc<usvg::fontdb::Database>, &'static str> {
    use usvg::fontdb::{Family, Query};

    // Snapshot Iced's font metadata once. Never hold the UI lock while shaping text.
    let mut db = iced::advanced::graphics::text::font_system()
        .write()
        .map_err(|_| "Could not access the desktop fonts")?
        .raw()
        .db()
        .clone();
    // Cosmic Text's generic aliases can point to fonts absent on this OS.
    // usvg also uses the serif alias as its last resort for named families.
    let families = [
        "Arial",
        "Helvetica",
        "DejaVu Sans",
        "Liberation Sans",
        "Noto Sans",
        "Noto Sans CJK SC",
        "Geist",
    ];
    let family = families
        .into_iter()
        .find(|name| {
            db.query(&Query {
                families: &[Family::Name(name)],
                ..Default::default()
            })
            .is_some()
        })
        .ok_or("No suitable diagram font")?;
    db.set_sans_serif_family(family);
    db.set_serif_family(family);
    Ok(Arc::new(db))
}

fn decode_svg(
    bytes: &[u8],
    max_width: u32,
    max_height: u32,
    diagram_background: Option<tiny_skia::Color>,
) -> Result<Handle, String> {
    let mut options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, _, _| None),
        },
        ..Default::default()
    };
    if diagram_background.is_some() {
        static FONTS: LazyLock<Result<Arc<usvg::fontdb::Database>, &str>> =
            LazyLock::new(diagram_fonts);
        options.fontdb = FONTS.clone()?;
        options.font_family = options
            .fontdb
            .family_name(&usvg::fontdb::Family::SansSerif)
            .to_owned();
    }
    let tree = usvg::Tree::from_data(bytes, &options).map_err(|error| error.to_string())?;
    let size = tree.size();
    let scale = (max_width as f32 / size.width())
        .min(max_height as f32 / size.height())
        .min(if diagram_background.is_some() {
            2.0
        } else {
            1.0
        });
    let width = ((size.width() * scale).ceil() as u32).min(max_width).max(1);
    let height = ((size.height() * scale).ceil() as u32)
        .min(max_height)
        .max(1);
    let mut pixmap =
        tiny_skia::Pixmap::new(width, height).ok_or("Could not allocate SVG preview")?;
    if let Some(background) = diagram_background {
        pixmap.fill(background);
    }
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    if diagram_background.is_some() {
        return Ok(Handle::from_rgba(width, height, pixmap.take()));
    }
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
