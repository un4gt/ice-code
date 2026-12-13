use crate::{BACKEND, Renderer};
use graphics::compositor::{Display, Information, SurfaceError, Window};
use graphics::core::Color;
use graphics::{Error, Settings, Shell, Viewport, error};
use iced_graphics as graphics;
use std::num::NonZeroU32;

pub struct Compositor {
    context: softbuffer::Context<Box<dyn Display>>,
    settings: Settings,
}

pub struct Surface {
    window: Option<softbuffer::Surface<Box<dyn Display>, Box<dyn Window>>>,
    configured: bool,
}

impl graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: Settings,
        display: impl Display,
        _window: impl Window,
        _shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, Error> {
        // Explicit opt-in keeps iced's default WGPU -> Tiny Skia fallback unchanged.
        if backend != Some(BACKEND) {
            return Err(Error::GraphicsAdapterNotFound {
                backend: BACKEND,
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.unwrap_or_default().to_owned(),
                },
            });
        }

        let context = softbuffer::Context::new(Box::new(display) as Box<dyn Display>)
            .map_err(|error| Error::BackendError(error.to_string()))?;
        Ok(Self { context, settings })
    }

    fn create_renderer(&self) -> Renderer {
        Renderer::new(self.settings.default_font, self.settings.default_text_size)
    }

    fn create_surface<W: Window + Clone>(&mut self, window: W, width: u32, height: u32) -> Surface {
        let window = softbuffer::Surface::new(&self.context, Box::new(window) as Box<dyn Window>)
            .inspect_err(|error| log::error!("Cannot create CPUI window surface: {error}"))
            .ok();
        let mut surface = Surface {
            window,
            configured: false,
        };
        self.configure_surface(&mut surface, width, height);
        surface
    }

    fn configure_surface(&mut self, surface: &mut Surface, width: u32, height: u32) {
        surface.configured = false;
        if let (Some(window), Some(width), Some(height)) = (
            &mut surface.window,
            NonZeroU32::new(width),
            NonZeroU32::new(height),
        ) {
            surface.configured = window
                .resize(width, height)
                .inspect_err(|error| log::error!("Cannot resize CPUI window surface: {error}"))
                .is_ok();
        }
    }

    fn information(&self) -> Information {
        Information {
            adapter: "CPU".to_owned(),
            backend: BACKEND.to_owned(),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Renderer,
        surface: &mut Surface,
        viewport: &Viewport,
        background: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), SurfaceError> {
        if !surface.configured {
            return Err(SurfaceError::Outdated);
        }
        let window = surface.window.as_mut().ok_or(SurfaceError::Lost)?;
        let pixels = renderer.draw(viewport, background).map_err(|error| {
            log::error!("CPUI frame failed: {error}");
            SurfaceError::Other
        })?;
        let mut buffer = window.buffer_mut().map_err(|_| SurfaceError::Lost)?;
        if buffer.len() != pixels.len() {
            return Err(SurfaceError::Outdated);
        }
        // softbuffer expects 0x00RRGGBB even when the source is opaque.
        for (target, source) in buffer.iter_mut().zip(pixels) {
            *target = source & 0x00ff_ffff;
        }
        on_pre_present();
        buffer.present().map_err(|_| SurfaceError::Lost)
    }

    fn screenshot(
        &mut self,
        renderer: &mut Renderer,
        viewport: &Viewport,
        background: Color,
    ) -> Vec<u8> {
        renderer.rgba(viewport, background)
    }
}
