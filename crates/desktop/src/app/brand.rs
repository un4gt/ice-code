use std::sync::LazyLock;

use ice_code_server::local::ProviderDriver;
use iced::{
    Center, Color, Element,
    widget::{
        image, row,
        svg::{Handle, Style, Svg},
    },
    window,
};
use shadcn_iced::icon::lucide;

pub(super) fn provider_icon<M: 'static>(
    driver: Option<ProviderDriver>,
    color: Color,
    size: u32,
) -> Element<'static, M> {
    macro_rules! provider_mark {
        ($name:literal) => {{
            static ICON: LazyLock<Handle> = LazyLock::new(|| {
                Handle::from_memory(
                    include_bytes!(concat!("../../../../assets/providers/", $name, ".svg"))
                        .as_slice(),
                )
            });
            ICON.clone()
        }};
    }
    let handle = match driver {
        Some(ProviderDriver::Codex) => provider_mark!("codex"),
        Some(ProviderDriver::Claude) => provider_mark!("claude"),
        Some(ProviderDriver::OpenCode) => provider_mark!("opencode"),
        Some(ProviderDriver::Pi) => provider_mark!("pi"),
        Some(ProviderDriver::Antigravity) => return antigravity_icon(size, color.a),
        Some(ProviderDriver::Acp) | None => {
            return lucide::BOT.sized(size).color(color).into();
        }
    };
    let rgb = Color { a: 1.0, ..color };
    Svg::new(handle)
        .width(size)
        .height(size)
        .opacity(color.a)
        .style(move |_, _| Style { color: Some(rgb) })
        .into()
}

pub(super) fn antigravity_icon<M: 'static>(size: u32, opacity: f32) -> Element<'static, M> {
    static ICON: LazyLock<image::Handle> = LazyLock::new(|| {
        image::Handle::from_bytes(
            include_bytes!("../../../../assets/providers/antigravity.png").as_slice(),
        )
    });
    image::Image::new(ICON.clone())
        .width(size)
        .height(size)
        .opacity(opacity.clamp(0.0, 1.0))
        .into()
}

pub(super) fn mark(dark: bool, size: u32) -> Svg<'static> {
    static DARK: LazyLock<Handle> = LazyLock::new(|| {
        Handle::from_memory(
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256"><path fill="#67e8f9" d="M83 26H168.37L194 51.63 62 87V47Z"/><path fill="#eaf4fa" d="M62 115 194 79.63V194L158 230H86L62 206Z"/></svg>"##
                .as_slice(),
        )
    });
    static LIGHT: LazyLock<Handle> = LazyLock::new(|| {
        Handle::from_memory(
            br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" width="256" height="256"><path fill="#0ea5c6" d="M83 26H168.37L194 51.63 62 87V47Z"/><path fill="#0f2434" d="M62 115 194 79.63V194L158 230H86L62 206Z"/></svg>"##
                .as_slice(),
        )
    });
    let handle = if dark { DARK.clone() } else { LIGHT.clone() };
    Svg::new(handle).width(size).height(size)
}

struct LogoAssets {
    light_mark: image::Handle,
    dark_mark: image::Handle,
    light_wordmark: image::Handle,
    dark_wordmark: image::Handle,
}

const MARK_X: u32 = 0;
const MARK_Y: u32 = 0;
const MARK_W: u32 = 83;
const MARK_H: u32 = 96;

const WORDMARK_X: u32 = 89;
const WORDMARK_Y: u32 = 17;
const WORDMARK_W: u32 = 137;
const WORDMARK_H: u32 = 35;

fn logo_assets() -> Option<&'static LogoAssets> {
    static ASSETS: LazyLock<Option<LogoAssets>> = LazyLock::new(|| {
        let rgba = ::image::load_from_memory(
            include_bytes!("../../../../assets/brand/icecode-logo.png").as_slice(),
        )
        .ok()?
        .to_rgba8();
        let light_mark =
            ::image::imageops::crop_imm(&rgba, MARK_X, MARK_Y, MARK_W, MARK_H).to_image();
        let light_wordmark =
            ::image::imageops::crop_imm(&rgba, WORDMARK_X, WORDMARK_Y, WORDMARK_W, WORDMARK_H)
                .to_image();
        let dark_mark = build_dark_mark(&light_mark);
        let dark_wordmark = build_dark_wordmark(&light_wordmark);

        Some(LogoAssets {
            light_mark: image::Handle::from_rgba(
                light_mark.width(),
                light_mark.height(),
                light_mark.into_raw(),
            ),
            dark_mark: image::Handle::from_rgba(
                dark_mark.width(),
                dark_mark.height(),
                dark_mark.into_raw(),
            ),
            light_wordmark: image::Handle::from_rgba(
                light_wordmark.width(),
                light_wordmark.height(),
                light_wordmark.into_raw(),
            ),
            dark_wordmark: image::Handle::from_rgba(
                dark_wordmark.width(),
                dark_wordmark.height(),
                dark_wordmark.into_raw(),
            ),
        })
    });
    ASSETS.as_ref()
}

fn is_ice_blue(r: u8, g: u8, b: u8) -> bool {
    b > 130 && g > 100 && i32::from(b) - i32::from(r) > 40
}

fn is_deep_navy(r: u8, g: u8, b: u8) -> bool {
    r < 75 && g < 100 && b < 125 && i32::from(r) <= i32::from(b) + 15
}

fn blend_channel(from: u8, to: u8, t: f32) -> u8 {
    let value = f32::from(from) + (f32::from(to) - f32::from(from)) * t;
    value.round().clamp(0.0, 255.0) as u8
}

fn build_dark_wordmark(source: &::image::RgbaImage) -> ::image::RgbaImage {
    let mut out = source.clone();
    for pixel in out.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        if a == 0 {
            continue;
        }
        if is_ice_blue(r, g, b) {
            // Preserve the signature ice-blue `code` & dot on `i`, with a subtle 10% luminance lift.
            pixel.0 = [
                blend_channel(r, 120, 0.24),
                blend_channel(g, 214, 0.24),
                blend_channel(b, 250, 0.24),
                a,
            ];
        } else {
            // Remap dark navy `ice` glyph pixels to crisp ice-white while preserving original AA alpha.
            pixel.0 = [238, 245, 250, a];
        }
    }
    out
}

fn build_dark_mark(source: &::image::RgbaImage) -> ::image::RgbaImage {
    let (width, height) = source.dimensions();
    let mut out = source.clone();

    // Pass 1: lift only the outer deep-navy plumage while preserving pupils, white rings,
    // orange beak, white belly, and laptop details.
    for y in 0..height {
        for x in 0..width {
            let [r, g, b, a] = source.get_pixel(x, y).0;
            if a == 0 {
                continue;
            }
            // Protect the penguin's eyes (white sclera rings + crisp dark pupils).
            let in_eye_box =
                (27..=33).contains(&y) && ((25..=32).contains(&x) || (50..=57).contains(&x));
            if in_eye_box {
                continue;
            }
            // Protect orange beak pixels.
            if i32::from(r) - i32::from(b) > 30 {
                continue;
            }
            // Protect white belly / forehead crest / terminal prompt text.
            if r > 195 && g > 195 && b > 195 {
                continue;
            }
            if is_ice_blue(r, g, b) {
                out.put_pixel(
                    x,
                    y,
                    ::image::Rgba([
                        blend_channel(r, 120, 0.16),
                        blend_channel(g, 214, 0.16),
                        blend_channel(b, 250, 0.16),
                        a,
                    ]),
                );
            } else if is_deep_navy(r, g, b) {
                // Lift deep navy plumage from ~#1B3448 to #335269 for clean dark-chrome separation.
                out.put_pixel(
                    x,
                    y,
                    ::image::Rgba([
                        blend_channel(r, 64, 0.65),
                        blend_channel(g, 98, 0.65),
                        blend_channel(b, 124, 0.65),
                        a,
                    ]),
                );
            }
        }
    }

    // Pass 2: add a subtle 1px frosted outer rim along the dark head/wing contour so the
    // silhouette never sinks into Forest or Graphite titlebars.
    for y in 0..height.min(66) {
        for x in 0..width {
            let [_, _, _, a] = source.get_pixel(x, y).0;
            if a >= 48 {
                continue;
            }
            let mut touches_plumage = false;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                        continue;
                    }
                    let [nr, ng, nb, na] = source.get_pixel(nx as u32, ny as u32).0;
                    if na > 140 && is_deep_navy(nr, ng, nb) {
                        touches_plumage = true;
                        break;
                    }
                }
                if touches_plumage {
                    break;
                }
            }
            if touches_plumage {
                let rim_alpha = 84u8.saturating_sub(a / 2);
                out.put_pixel(x, y, ::image::Rgba([220, 242, 255, rim_alpha]));
            }
        }
    }

    out
}

pub(super) fn brand_mark<M: 'static>(dark: bool, height: f32) -> Element<'static, M> {
    brand_mark_alpha(dark, height, 1.0)
}

pub(super) fn brand_mark_alpha<M: 'static>(
    dark: bool,
    height: f32,
    opacity: f32,
) -> Element<'static, M> {
    let opacity = opacity.clamp(0.0, 1.0);
    let width = height * (MARK_W as f32 / MARK_H as f32);
    if let Some(assets) = logo_assets() {
        let handle = if dark {
            assets.dark_mark.clone()
        } else {
            assets.light_mark.clone()
        };
        image::Image::new(handle)
            .width(width)
            .height(height)
            .opacity(opacity)
            .content_fit(iced::ContentFit::Contain)
            .into()
    } else {
        lucide::SPARKLES.sized(height).into()
    }
}

/// Framed 48×48 V2 brand emblem for the draft home hero (`accent@9%` fill + `1px accent@20%` rim).
#[allow(dead_code)]
pub(super) fn draft_emblem<M: 'static>(cs: super::style::Colors) -> Element<'static, M> {
    let fill = cs.accent.scale_alpha(if cs.dark { 0.12 } else { 0.09 });
    let stroke = cs.accent.scale_alpha(if cs.dark { 0.26 } else { 0.20 });
    super::style::bordered_surface(
        brand_mark_alpha(cs.dark, 30.0, cs.opacity),
        fill,
        stroke,
        13.0,
    )
    .center(48)
    .into()
}

pub(super) fn titlebar_logo<M: 'static>(dark: bool) -> Element<'static, M> {
    const MARK_HEIGHT: f32 = 22.0;
    const WORDMARK_HEIGHT: f32 = 15.5;
    const WORDMARK_WIDTH: f32 = WORDMARK_HEIGHT * (WORDMARK_W as f32 / WORDMARK_H as f32);

    let Some(assets) = logo_assets() else {
        return brand_mark(dark, MARK_HEIGHT);
    };
    let wordmark = if dark {
        assets.dark_wordmark.clone()
    } else {
        assets.light_wordmark.clone()
    };

    row![
        brand_mark(dark, MARK_HEIGHT),
        image::Image::new(wordmark)
            .width(WORDMARK_WIDTH)
            .height(WORDMARK_HEIGHT)
            .content_fit(iced::ContentFit::Contain),
    ]
    .spacing(6)
    .align_y(Center)
    .into()
}

pub(super) const APP_ICON_PNG: &[u8] =
    include_bytes!("../../../../assets/brand/public/icon-192x192.png");

pub(super) fn window_icon() -> window::Icon {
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
