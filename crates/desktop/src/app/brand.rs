use std::sync::LazyLock;

use iced::{
    widget::svg::{Handle, Svg},
    window,
};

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
