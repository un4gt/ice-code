use crate::{images::render_tile, paint::rect};
use cpui_render::{Color, FillRule, Frame, LineCap, LineJoin, Path, StrokeStyle};
use iced_graphics::core::{Rectangle, Renderer as _, Transformation};
use iced_graphics::geometry::Renderer as _;
use iced_tiny_skia::{Geometry, Primitive, Renderer};
use tiny_skia::{PathSegment, Shader};

pub(super) fn draw(
    frame: &mut Frame<'_>,
    vectors: &mut Renderer,
    primitives: &[Primitive],
    transform: Transformation,
    clip: Rectangle,
) {
    // Compiled gradient shaders and dash arrays are private in tiny-skia.
    // Rasterize the group together in this case to preserve painter's order.
    if primitives.iter().any(|primitive| match primitive {
        Primitive::Fill { paint, .. } => !matches!(paint.shader, Shader::SolidColor(_)),
        Primitive::Stroke { paint, stroke, .. } => {
            stroke.dash.is_some() || !matches!(paint.shader, Shader::SolidColor(_))
        }
    }) {
        render_tile(frame, vectors, clip, |renderer| {
            renderer.with_transformation(transform, |renderer| {
                renderer.draw_geometry(Geometry::Live {
                    primitives: primitives.to_vec(),
                    clip_bounds: clip * transform.inverse(),
                    images: Vec::new(),
                    text: Vec::new(),
                });
            });
        });
        return;
    }

    let scale = transform.scale_factor();
    let offset = transform.translation();
    let point = |p: tiny_skia::Point| (p.x * scale + offset.x, p.y * scale + offset.y);
    let mut path = Path::new();
    for primitive in primitives {
        let (source, paint) = match primitive {
            Primitive::Fill { path, paint, .. } | Primitive::Stroke { path, paint, .. } => {
                (path, paint)
            }
        };
        let Shader::SolidColor(ink) = paint.shader else {
            continue;
        };
        // iced_tiny_skia built the paint for a BGRA window buffer.
        let color = Color {
            r: ink.blue(),
            g: ink.green(),
            b: ink.red(),
            a: ink.alpha(),
        };
        path.clear();
        for segment in source.segments() {
            match segment {
                PathSegment::MoveTo(p) => {
                    let (x, y) = point(p);
                    path.move_to(x, y);
                }
                PathSegment::LineTo(p) => {
                    let (x, y) = point(p);
                    path.line_to(x, y);
                }
                PathSegment::QuadTo(control, p) => {
                    let (cx, cy) = point(control);
                    let (x, y) = point(p);
                    path.quad_to(cx, cy, x, y);
                }
                PathSegment::CubicTo(first, second, p) => {
                    let (ax, ay) = point(first);
                    let (bx, by) = point(second);
                    let (x, y) = point(p);
                    path.cubic_to(ax, ay, bx, by, x, y);
                }
                PathSegment::Close => {
                    path.close();
                }
            }
        }
        match primitive {
            Primitive::Fill { rule, .. } => {
                let rule = match rule {
                    tiny_skia::FillRule::Winding => FillRule::NonZero,
                    tiny_skia::FillRule::EvenOdd => FillRule::EvenOdd,
                };
                frame.fill_path(&path, rule, color, rect(clip));
            }
            Primitive::Stroke { stroke, .. } => {
                let cap = match stroke.line_cap {
                    tiny_skia::LineCap::Butt => LineCap::Butt,
                    tiny_skia::LineCap::Square => LineCap::Square,
                    tiny_skia::LineCap::Round => LineCap::Round,
                };
                let join = match stroke.line_join {
                    tiny_skia::LineJoin::Miter | tiny_skia::LineJoin::MiterClip => LineJoin::Miter,
                    tiny_skia::LineJoin::Round => LineJoin::Round,
                    tiny_skia::LineJoin::Bevel => LineJoin::Bevel,
                };
                let style = StrokeStyle::new(stroke.width * scale)
                    .cap(cap)
                    .join(join)
                    .miter_limit(stroke.miter_limit);
                frame.stroke_path(&path, style, color, rect(clip));
            }
        }
    }
}
