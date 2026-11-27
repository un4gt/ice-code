use std::sync::LazyLock;

use iced::{
    Color, Element,
    widget::svg::{Handle, Style, Svg},
    window,
};
use shadcn_iced::icon::lucide;
use t3coder_server::local::ProviderDriver;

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
        Some(ProviderDriver::Acp) | None => {
            return lucide::BOT.sized(size).color(color).into();
        }
    };
    Svg::new(handle)
        .width(size)
        .height(size)
        .style(move |_, _| Style { color: Some(color) })
        .into()
}

pub(super) fn titlebar_icon() -> Svg<'static> {
    static MARK: LazyLock<Handle> = LazyLock::new(|| {
        Handle::from_memory(include_bytes!("../../../../assets/brand/ice-code-mark.svg").as_slice())
    });
    Svg::new(MARK.clone()).width(18).height(18)
}

pub(super) fn window_icon() -> window::Icon {
    static ICON: LazyLock<window::Icon> = LazyLock::new(|| {
        window::icon::from_file_data(
            include_bytes!("../../../../assets/brand/public/icon-192x192.png"),
            None,
        )
        .expect("the embedded ice code icon must be a valid PNG")
    });
    ICON.clone()
}
