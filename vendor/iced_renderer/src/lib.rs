//! The official renderer for iced.
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "wgpu-bare")]
pub use iced_wgpu as wgpu;

pub mod fallback;

pub use iced_graphics as graphics;
pub use iced_graphics::core;

#[cfg(feature = "geometry")]
pub use iced_graphics::geometry;

/// The default graphics renderer for [`iced`].
///
/// [`iced`]: https://github.com/iced-rs/iced
pub type Renderer = renderer::Renderer;

/// The default graphics compositor for [`iced`].
///
/// [`iced`]: https://github.com/iced-rs/iced
pub type Compositor = renderer::Compositor;

#[cfg(feature = "cpui")]
static DEFAULT_BACKENDS: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

#[cfg(feature = "cpui")]
static ACTIVE_BACKEND: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Set the process-wide window backend preference before opening the first window.
/// A comma-separated list is tried in order. ICED_BACKEND still takes precedence.
#[cfg(feature = "cpui")]
pub fn set_default_backends(backends: &'static str) {
    let _ = DEFAULT_BACKENDS.set(backends);
}

/// Backend reported by the first window compositor, independent of headless renderers.
#[cfg(feature = "cpui")]
pub fn active_backend() -> Option<&'static str> {
    ACTIVE_BACKEND.get().map(String::as_str)
}

#[cfg(feature = "cpui")]
mod renderer {
    use crate::fallback;

    // Keep Tiny Skia in the secondary slot for offscreen chart rendering.
    pub type Renderer = fallback::Renderer<
        fallback::Renderer<iced_wgpu::Renderer, iced_cpui::Renderer>,
        iced_tiny_skia::Renderer,
    >;

    pub type Compositor = fallback::Compositor<
        fallback::Compositor<iced_wgpu::window::Compositor, iced_cpui::Compositor>,
        iced_tiny_skia::window::Compositor,
    >;
}

#[cfg(all(feature = "wgpu-bare", feature = "tiny-skia", not(feature = "cpui")))]
mod renderer {
    pub type Renderer = crate::fallback::Renderer<
        iced_wgpu::Renderer,
        iced_tiny_skia::Renderer,
    >;

    pub type Compositor = crate::fallback::Compositor<
        iced_wgpu::window::Compositor,
        iced_tiny_skia::window::Compositor,
    >;
}

#[cfg(all(feature = "wgpu-bare", not(feature = "tiny-skia")))]
mod renderer {
    pub type Renderer = iced_wgpu::Renderer;
    pub type Compositor = iced_wgpu::window::Compositor;
}

#[cfg(all(not(feature = "wgpu-bare"), feature = "tiny-skia"))]
mod renderer {
    pub type Renderer = iced_tiny_skia::Renderer;
    pub type Compositor = iced_tiny_skia::window::Compositor;
}

#[cfg(not(any(feature = "wgpu-bare", feature = "tiny-skia")))]
mod renderer {
    #[cfg(not(debug_assertions))]
    compile_error!(
        "Cannot compile `iced_renderer` in release mode \
        without a renderer feature enabled. \
        Enable either the `wgpu` or `tiny-skia` feature, or both."
    );

    pub type Renderer = ();
    pub type Compositor = ();
}
