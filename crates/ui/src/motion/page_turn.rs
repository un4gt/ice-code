use std::{f32::consts::TAU, sync::OnceLock, time::Duration};

use crate::brand::{MARK_BODY, MARK_TOP};
use iced::advanced::svg;

const PERIOD_MS: u128 = 2400;
const FRAMES: usize = 72;

pub(super) fn frame(elapsed: Duration, dark: bool) -> svg::Handle {
    // Share the vector frames across runs, windows and DPI changes.
    static CACHE: [[OnceLock<svg::Handle>; FRAMES]; 2] =
        [const { [const { OnceLock::new() }; FRAMES] }; 2];
    let index = ((elapsed.as_millis() % PERIOD_MS) * FRAMES as u128 / PERIOD_MS) as usize;
    CACHE[usize::from(dark)][index]
        .get_or_init(|| {
            svg::Handle::from_memory(mark(index as f32 / FRAMES as f32, dark).into_bytes())
        })
        .clone()
}

fn mark(phase: f32, dark: bool) -> String {
    let (top, body, back, edge) = if dark {
        ("#76f2d9", "#e0f5f1", "#76f2d9", "#1ba69e")
    } else {
        ("#1cb6a4", "#153e43", "#087f79", "#6fedce")
    };
    // The lower facet follows the upper one. Only the face turns edge-on;
    // the rim stays visible and the layout always reserves the whole square.
    let facet = |path: &str, front: &str, delay: f32| {
        let t = (((phase - delay).rem_euclid(1.0) - 0.075) / 0.66).clamp(0.0, 1.0);
        let (side, width) = (t * t * (3.0 - 2.0 * t) * TAU).sin_cos();
        let color = if width >= 0.0 { front } else { back };
        let offset = side * 1.05;
        let rim = width.abs() * 0.9 + 0.1;
        format!(
            r#"<path fill="{edge}" transform="translate({offset} 0) scale({rim} 1) translate(-128 -128)" d="{path}"/>
               <path fill="{color}" transform="scale({width} 1) translate(-128 -128)" d="{path}"/>"#
        )
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
           <g transform="translate(12 12) scale(0.092)">{}{}</g></svg>"#,
        facet(MARK_BODY, body, 0.155),
        facet(MARK_TOP, top, 0.0),
    )
}
