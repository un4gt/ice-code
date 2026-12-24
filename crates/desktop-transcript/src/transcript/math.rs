//! Formula rendering uses the same transparent SVG decoder as other chat images.
use std::{collections::VecDeque, sync::Arc};

use iced::{Color, Task, widget::image::Handle};
use ratex_layout::{LayoutOptions, layout, to_display_list, validate_layout};
use ratex_svg::{SvgColorSyntax, SvgOptions, render_to_svg_with_color_syntax};
use ratex_types::math_style::MathStyle;
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::{Message, media};

mod markdown;
#[cfg(test)]
mod tests;
pub(super) use markdown::{Document, Formula, lookup, parser, prompt_content, protect};

const MAX_SOURCE_BYTES: usize = 8192;
const MAX_CACHE_BYTES: usize = 12 * 1024 * 1024;
const MAX_ENTRIES: usize = 192;
static RENDER_SLOT: Semaphore = Semaphore::const_new(1);

#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    pub(super) tex: Arc<str>,
    pub(super) display: bool,
    pub(super) color: Color,
}

#[derive(Clone, Debug)]
pub struct Rendered {
    pub(super) handle: Handle,
    pub(super) width_em: f32,
    pub(super) center_em: f32,
}

#[derive(Default)]
pub(super) struct Cache {
    entries: VecDeque<(Key, State)>,
    pub(super) bytes: usize,
}

pub(super) enum State {
    Pending(Arc<Uuid>),
    Ready(Rendered),
    Failed,
}

impl Cache {
    pub(super) fn get(&self, key: &Key) -> Option<&State> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, state)| state)
    }

    pub(super) fn load(&mut self, key: Key) -> Task<Message> {
        if self.get(&key).is_some() {
            return Task::none();
        }
        if self.entries.len() >= MAX_ENTRIES {
            self.evict();
        }
        let request = Uuid::new_v4();
        let ticket = Arc::new(request);
        let pending = Arc::downgrade(&ticket);
        self.entries
            .push_back((key.clone(), State::Pending(ticket)));
        Task::perform(
            async move {
                let permit = RENDER_SLOT.acquire().await.ok()?;
                // Skip queued work after switching threads or evicting the entry.
                pending.upgrade()?;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    render(&key)
                })
                .await
                .ok()
                .flatten()
            },
            move |image| Message::FormulaLoaded { request, image },
        )
    }

    pub(super) fn finish(&mut self, request: Uuid, image: Option<Rendered>) -> bool {
        let Some((_, state)) = self
            .entries
            .iter_mut()
            .find(|(_, state)| matches!(state, State::Pending(id) if **id == request))
        else {
            return false;
        };
        let Some(rendered) = image else {
            *state = State::Failed;
            return false;
        };
        self.bytes += media::rgba_bytes(&rendered.handle);
        *state = State::Ready(rendered);
        while self.bytes > MAX_CACHE_BYTES {
            self.evict();
        }
        true
    }

    fn evict(&mut self) {
        if let Some((_, State::Ready(rendered))) = self.entries.pop_front() {
            self.bytes -= media::rgba_bytes(&rendered.handle);
        }
    }
}

fn render(key: &Key) -> Option<Rendered> {
    let style = if key.display {
        MathStyle::Display
    } else {
        MathStyle::Text
    };
    let Color { r, g, b, a } = key.color;
    let options = LayoutOptions::default()
        .with_style(style)
        .with_color(ratex_types::color::Color::new(r, g, b, a));
    let ast = ratex_parser::parser::parse(&key.tex).ok()?;
    let boxes = layout(&ast, &options);
    validate_layout(&boxes).ok()?;
    let list = to_display_list(&boxes);
    if list.items.is_empty()
        || list.items.len() > 2048
        || !(0.0..=256.0).contains(&list.width)
        || !(0.0..=64.0).contains(&list.total_height())
    {
        return None;
    }
    // 18 pt gives 24 px/em in resvg. Larger downscales lose thin strokes
    // under the GPU's linear filter at the default 14 px chat size.
    let options = SvgOptions {
        font_size: 18.0,
        padding: 2.0,
        stroke_width: 1.2,
        embed_glyphs: true,
        ..Default::default()
    };
    let svg = render_to_svg_with_color_syntax(&list, &options, SvgColorSyntax::Rgb);
    if svg.len() > 4 * 1024 * 1024 {
        return None;
    }
    let handle = media::decode_with_bounds(svg.into_bytes(), true, 2048, 768, false).ok()?;
    if let Handle::Rgba { pixels, .. } = &handle
        && !pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0)
    {
        return None;
    }
    Some(Rendered {
        handle,
        width_em: (list.width + 2.0 * options.padding / options.font_size) as f32,
        center_em: ((list.height - list.depth) / 2.0) as f32,
    })
}
