use std::sync::LazyLock;

use ice_code_server::local::ProviderDriver;
use iced::{
    Color, Element,
    widget::{
        image,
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

pub(super) fn titlebar_icon(dark: bool) -> Svg<'static> {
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
    Svg::new(handle).width(17).height(17)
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
