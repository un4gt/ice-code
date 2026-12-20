use super::*;
use crate::style::Colors;
use iced::Color;

fn luminance(c: Color) -> f32 {
    let [r, g, b, _] = c.into_linear();
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: Color, b: Color) -> f32 {
    let a = luminance(a);
    let b = luminance(b);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn graphic_color_on(mut color: Color, bg: Color) -> Color {
    let target = if contrast(Color::BLACK, bg) > contrast(Color::WHITE, bg) {
        0.
    } else {
        1.
    };
    for _ in 0..32 {
        if contrast(color, bg) >= 3.02 {
            break;
        }
        color.r += (target - color.r) * 0.1;
        color.g += (target - color.g) * 0.1;
        color.b += (target - color.b) * 0.1;
    }
    color
}
fn css(color: Color) -> String {
    let [r, g, b, _] = color.into_rgba8();
    format!("#{r:02x}{g:02x}{b:02x}")
}

pub(super) fn viewport(cs: Colors, width: u32, zoom: f32) -> Viewport {
    let scale = f32::from_bits(SCALE.load(Ordering::Relaxed)) * zoom;
    let accent = css(graphic_color_on(cs.accent, cs.background));
    let variables = json!({
        "--background":css(cs.background),"--foreground":css(cs.text),"--muted":css(cs.muted_surface),
        "--muted-foreground":css(cs.muted_foreground),"--card":css(cs.surface),"--card-foreground":css(cs.text),
        "--popover":css(cs.surface_overlay),"--popover-foreground":css(cs.text),"--secondary":css(cs.secondary),
        "--secondary-foreground":css(cs.secondary_foreground),"--border":css(cs.border),"--input":css(cs.input),
        "--ring":css(cs.focus),"--primary":css(cs.message_action),"--primary-foreground":css(cs.message_action_foreground),
        "--accent":accent,"--accent-foreground":css(cs.accent_foreground),"--accent-surface":css(cs.accent_surface),
        "--accent-surface-foreground":css(cs.accent_surface_foreground),"--destructive":css(cs.danger),"--destructive-foreground":css(cs.danger_foreground),
        "--warning":css(cs.warning),"--success":css(cs.success),"--info":css(cs.accent),
        "--code-background":css(cs.code_background),"--code-foreground":css(cs.code_foreground),
        "--chart-1":accent,"--chart-2":css(cs.success),"--chart-3":css(cs.warning),
        "--chart-4":if cs.dark{"#cf9ceb"}else{"#8252a8"},"--chart-5":if cs.dark{"#88cdd0"}else{"#287c84"},
        "--chart-6":css(cs.danger),"--radius":"0.625rem","--font-sans":"system-ui, sans-serif","--font-mono":"ui-monospace, monospace"
    });
    Viewport {
        width,
        scale,
        dark: cs.dark,
        variables,
    }
}

#[test]
fn graphic_contrast() {
    for bg in [Color::WHITE, Color::BLACK, Color::from_rgb8(120, 130, 140)] {
        assert!(contrast(graphic_color_on(bg, bg), bg) >= 3.);
    }
}
