use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use ice::provider::{ProviderCatalogs, ProviderDriver};
use iced::{Color, Element, widget::image, window};
use resvg::{tiny_skia, usvg};
use shadcn_iced::icon::lucide;

const MAX_CACHED_ICONS: usize = 128;
type IconKey = (&'static str, u32, Option<[u8; 3]>);

fn cached_icon(key: IconKey, render: impl FnOnce() -> image::Handle) -> image::Handle {
    static CACHE: LazyLock<Mutex<HashMap<IconKey, image::Handle>>> = LazyLock::new(Mutex::default);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(handle) = cache.get(&key) {
        return handle.clone();
    }
    if cache.len() >= MAX_CACHED_ICONS {
        cache.clear();
    }
    let handle = render();
    cache.insert(key, handle.clone());
    handle
}

fn rasterize_svg(bytes: &[u8], px: u32) -> Option<tiny_skia::Pixmap> {
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, _, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(bytes, &options).ok()?;
    let size = tree.size();
    if size.width() <= 0.0 || size.height() <= 0.0 {
        return None;
    }
    let mut pixmap = tiny_skia::Pixmap::new(px, px)?;
    let scale = (px as f32 / size.width()).min(px as f32 / size.height());
    let dx = (px as f32 - size.width() * scale) * 0.5;
    let dy = (px as f32 - size.height() * scale) * 0.5;
    let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(dx, dy);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(pixmap)
}

pub fn svg_rgba(bytes: &[u8], px: u32) -> image::Handle {
    let Some(pixmap) = rasterize_svg(bytes, px) else {
        return image::Handle::from_rgba(1, 1, vec![0, 0, 0, 0]);
    };
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let pixel = pixel.demultiply();
            [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
        })
        .collect::<Vec<_>>();
    image::Handle::from_rgba(pixmap.width(), pixmap.height(), rgba)
}

pub struct SvgMask {
    px: u32,
    alpha: Vec<u8>,
}

impl SvgMask {
    pub fn from_svg(bytes: &[u8], px: u32) -> Self {
        let Some(pixmap) = rasterize_svg(bytes, px) else {
            return Self {
                px: 1,
                alpha: vec![0],
            };
        };
        let alpha = pixmap.pixels().iter().map(|pixel| pixel.alpha()).collect();
        Self { px, alpha }
    }

    pub fn tinted(&self, key: &'static str, color: Color) -> image::Handle {
        let [r, g, b, _] = color.into_rgba8();
        cached_icon((key, self.px, Some([r, g, b])), || self.colorize([r, g, b]))
    }

    fn colorize(&self, [r, g, b]: [u8; 3]) -> image::Handle {
        let mut rgba = Vec::with_capacity(self.alpha.len() * 4);
        for &a in &self.alpha {
            if a > 0 {
                rgba.extend_from_slice(&[r, g, b, a]);
            } else {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
        image::Handle::from_rgba(self.px, self.px, rgba)
    }
}

pub fn driver_for(
    instance_id: &str,
    providers: Option<&ProviderCatalogs>,
) -> Option<ProviderDriver> {
    if let Some(catalog) = providers.and_then(|catalogs| catalogs.get(instance_id)) {
        return Some(catalog.driver);
    }
    // A saved thread can arrive before its environment's catalog.
    let id = instance_id.to_ascii_lowercase();
    if id.starts_with("codex") {
        Some(ProviderDriver::Codex)
    } else if id.starts_with("claude") {
        Some(ProviderDriver::Claude)
    } else if id.starts_with("pi") {
        Some(ProviderDriver::Pi)
    } else if id.starts_with("opencode") {
        Some(ProviderDriver::OpenCode)
    } else if id.starts_with("antigravity") {
        Some(ProviderDriver::Antigravity)
    } else {
        None
    }
}

pub fn provider_icon<M: 'static>(
    driver: Option<ProviderDriver>,
    color: Color,
    size: u32,
) -> Element<'static, M> {
    // Keep the original oversampled textures in views without window metrics.
    let pixels = match driver {
        Some(ProviderDriver::Codex | ProviderDriver::Pi) => 36,
        _ => 48,
    };
    provider_image(
        driver,
        color,
        size as f32,
        pixels,
        image::FilterMethod::default(),
    )
}

/// Fit an icon to a logical slot with one raster sample per display pixel.
pub fn provider_icon_at_scale<M: 'static>(
    driver: Option<ProviderDriver>,
    color: Color,
    size: u32,
    scale_factor: f32,
) -> Element<'static, M> {
    // Keep the slot stable across monitors and fit a whole number of pixels inside it.
    let pixels = (size as f32 * scale_factor).floor() as u32;
    if !(1..=128).contains(&pixels) {
        return provider_icon(driver, color, size);
    }
    let icon = provider_image(
        driver,
        color,
        pixels as f32 / scale_factor,
        pixels,
        image::FilterMethod::Nearest,
    );
    iced::widget::container(icon).center(size).into()
}

fn provider_image<M: 'static>(
    driver: Option<ProviderDriver>,
    color: Color,
    size: f32,
    pixels: u32,
    filter: image::FilterMethod,
) -> Element<'static, M> {
    let tinted = |key, bytes: &[u8]| {
        let [r, g, b, _] = color.into_rgba8();
        cached_icon((key, pixels, Some([r, g, b])), || {
            SvgMask::from_svg(bytes, pixels).colorize([r, g, b])
        })
    };
    let original = |key, bytes: &[u8]| cached_icon((key, pixels, None), || svg_rgba(bytes, pixels));
    let handle = match driver {
        Some(ProviderDriver::Codex) => tinted(
            "provider/codex",
            include_bytes!("../../../assets/providers/codex.svg"),
        ),
        Some(ProviderDriver::Pi) => tinted(
            "provider/pi",
            include_bytes!("../../../assets/providers/pi.svg"),
        ),
        Some(ProviderDriver::Claude) => original(
            "provider/claude",
            include_bytes!("../../../assets/providers/claude.svg"),
        ),
        Some(ProviderDriver::OpenCode) if crate::style::is_dark(color) => original(
            "provider/opencode",
            include_bytes!("../../../assets/providers/opencode.svg"),
        ),
        Some(ProviderDriver::OpenCode) => original(
            "provider/opencode-dark",
            include_bytes!("../../../assets/providers/opencode-dark.svg"),
        ),
        Some(ProviderDriver::Antigravity) => {
            cached_icon(("provider/antigravity", pixels, None), || {
                let bytes = include_bytes!("../../../assets/providers/antigravity.png");
                match ::image::load_from_memory_with_format(bytes, ::image::ImageFormat::Png) {
                    Ok(decoded) => {
                        let resized = decoded.thumbnail(pixels, pixels).into_rgba8();
                        image::Handle::from_rgba(
                            resized.width(),
                            resized.height(),
                            resized.into_raw(),
                        )
                    }
                    Err(_) => image::Handle::from_rgba(1, 1, vec![0, 0, 0, 0]),
                }
            })
        }
        Some(ProviderDriver::Acp) | None => return lucide::BOT.sized(size).color(color).into(),
    };
    image::Image::new(handle)
        .width(size)
        .height(size)
        .filter_method(filter)
        .opacity(color.a.clamp(0.0, 1.0))
        .into()
}

pub fn antigravity_icon<M: 'static>(size: u32, opacity: f32) -> Element<'static, M> {
    provider_icon(
        Some(ProviderDriver::Antigravity),
        Color::BLACK.scale_alpha(opacity),
        size,
    )
}

pub fn titlebar_icon(dark: bool) -> image::Image<image::Handle> {
    static DARK: LazyLock<image::Handle> = LazyLock::new(|| {
        svg_rgba(
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256"><path fill="#67e8f9" d="M83 26H168.37L194 51.63 62 87V47Z"/><path fill="#eaf4fa" d="M62 115 194 79.63V194L158 230H86L62 206Z"/></svg>"##,
            36,
        )
    });
    static LIGHT: LazyLock<image::Handle> = LazyLock::new(|| {
        svg_rgba(
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256"><path fill="#0ea5c6" d="M83 26H168.37L194 51.63 62 87V47Z"/><path fill="#0f2434" d="M62 115 194 79.63V194L158 230H86L62 206Z"/></svg>"##,
            36,
        )
    });
    let handle = if dark { DARK.clone() } else { LIGHT.clone() };
    image::Image::new(handle).width(17).height(17)
}

pub const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/brand/public/icon-192x192.png");

pub fn window_icon() -> window::Icon {
    static ICON: LazyLock<window::Icon> = LazyLock::new(|| {
        window::icon::from_file_data(APP_ICON_PNG, None)
            .expect("the embedded ice code icon must be a valid PNG")
    });
    ICON.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Font, Pixels, Rectangle, Renderer, Size, Theme,
        advanced::{
            layout::{Layout, Limits},
            mouse,
            renderer::{self, Headless, Renderer as _},
            widget::Tree,
        },
    };

    #[test]
    fn prerasterized_svgs_produce_visible_pixels_without_fontdb() {
        let mask = SvgMask::from_svg(include_bytes!("../../../assets/providers/codex.svg"), 36);
        assert_eq!(mask.px, 36);
        assert!(mask.alpha.iter().any(|&a| a > 0));
        let handle = mask.tinted("test/codex", Color::WHITE);
        assert!(matches!(
            handle,
            image::Handle::Rgba {
                width: 36,
                height: 36,
                ..
            }
        ));
        let dark = svg_rgba(
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256"><path fill="#67e8f9" d="M83 26H168.37L194 51.63 62 87V47Z"/></svg>"##,
            36,
        );
        assert!(matches!(
            dark,
            image::Handle::Rgba {
                width: 36,
                height: 36,
                ..
            }
        ));
    }

    #[tokio::test]
    #[ignore = "requires a wgpu adapter"]
    async fn antigravity_icon_stays_visible_across_view_rebuilds() {
        let mut renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("wgpu"))
            .await
            .expect("headless GPU renderer");
        let size = Size::new(32, 32);
        let viewport = Rectangle::with_size(Size::new(32.0, 32.0));
        let icon = || provider_icon::<()>(Some(ProviderDriver::Antigravity), Color::BLACK, 16);
        let mut draw = |element: &mut Element<'static, ()>| {
            let mut tree = Tree::new(&*element);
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
                &Theme::Light,
                &renderer::Style {
                    text_color: Color::BLACK,
                },
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &viewport,
            );
            renderer
                .screenshot(size, 1.0, Color::WHITE)
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0].abs_diff(p[2]) > 30)
        };
        let mut first = icon();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        while !draw(&mut first) {
            assert!(
                std::time::Instant::now() < deadline,
                "initial icon never appeared"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        for frame in 1..=8 {
            assert!(draw(&mut icon()), "blank icon on rebuilt frame {frame}");
        }
    }
}
