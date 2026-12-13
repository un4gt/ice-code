use iced_cpui::Renderer;
use iced_graphics::core::{
    Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Size, Vector,
    image::{Handle, Image, Renderer as _},
    renderer::{Headless, Quad},
};
use iced_graphics::geometry::{Frame, Renderer as _};

#[test]
fn rounded_border_does_not_fill_the_inner_corners() {
    let mut renderer = Renderer::new(Font::default(), Pixels(14.0));
    let bounds = Rectangle::with_size(Size::new(60.0, 40.0));
    renderer.reset(bounds);
    renderer.fill_quad(
        Quad {
            bounds,
            border: Border {
                color: Color::BLACK,
                width: 1.0,
                radius: 16.0.into(),
            },
            ..Quad::default()
        },
        Color::WHITE,
    );
    let rgba = renderer.screenshot(Size::new(60, 40), 1.0, Color::TRANSPARENT);
    let pixel = |x: usize, y: usize| &rgba[(y * 60 + x) * 4..][..4];
    assert_eq!(pixel(0, 0), [0, 0, 0, 0]);
    assert_eq!(pixel(30, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(8, 8), [255, 255, 255, 255]);
}

#[test]
fn fractional_dpi_preserves_size_clip_and_image_channels_after_resize() {
    let mut renderer = Renderer::new(Font::default(), Pixels(14.0));
    let bounds = Rectangle::with_size(Size::new(16.0, 16.0));
    renderer.reset(bounds);
    let _ = renderer.screenshot(Size::new(16, 16), 1.0, Color::BLACK);
    renderer.reset(bounds);
    let clip = Rectangle::new(Point::new(4.0, 4.0), Size::new(4.0, 4.0));
    let handle = Handle::from_rgba(1, 1, vec![255, 0, 32, 255]);
    renderer.with_translation(Vector::new(4.0, 0.0), |renderer| {
        renderer.draw_image(Image::new(handle), bounds, clip);
    });
    let rgba = renderer.screenshot(Size::new(21, 20), 1.25, Color::WHITE);
    assert_eq!(rgba.len(), 21 * 20 * 4);
    let pixel = |x: usize, y: usize| &rgba[(y * 21 + x) * 4..][..4];
    assert_eq!(pixel(9, 7), [255; 4]);
    assert_eq!(pixel(10, 7), [255, 0, 32, 255]);
    assert_eq!(pixel(15, 7), [255; 4]);
    assert_eq!(pixel(20, 19), [255; 4]);
}

#[test]
fn translated_canvas_converts_bgra_paint_and_clips_the_path() {
    let mut renderer = Renderer::new(Font::default(), Pixels(14.0));
    renderer.reset(Rectangle::with_size(Size::new(24.0, 16.0)));
    let mut canvas = Frame::new(&renderer, Size::new(10.0, 8.0));
    canvas.fill_rectangle(
        Point::ORIGIN,
        Size::new(20.0, 12.0),
        Color::from_rgb8(241, 80, 32),
    );
    renderer.with_translation(Vector::new(4.0, 2.0), |renderer| {
        renderer.draw_geometry(canvas.into_geometry());
    });
    let rgba = renderer.screenshot(Size::new(24, 16), 1.0, Color::WHITE);
    let pixel = |x: usize, y: usize| &rgba[(y * 24 + x) * 4..][..4];
    assert_eq!(pixel(3, 4), [255; 4]);
    assert_eq!(pixel(6, 4), [241, 80, 32, 255]);
    assert_eq!(pixel(14, 4), [255; 4]);
}
