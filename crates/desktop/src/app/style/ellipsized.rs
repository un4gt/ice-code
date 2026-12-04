use iced::{
    Color, Element, Length, Pixels, Rectangle, Renderer, Shrink, Size, Theme,
    advanced::{
        Layout, Widget, layout, mouse, renderer,
        text::{self, Paragraph, Renderer as TextRenderer, paragraph::Plain},
        widget::{Operation, Tree, tree},
    },
    widget::text as text_widget,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::app::style;

type Shaped = <Renderer as TextRenderer>::Paragraph;

pub(in crate::app) fn label<Message: 'static>(
    value: &str,
    color: Color,
    width: Length,
) -> Element<'static, Message> {
    sized_label(value, Some(color), width, style::TEXT_SIZE as f32)
}

pub(super) fn sized_label<'a, Message: 'a>(
    value: &str,
    color: Option<Color>,
    width: Length,
    size: f32,
) -> Element<'a, Message> {
    Element::new(Title {
        value: value.split_whitespace().collect::<Vec<_>>().join(" "),
        color,
        width,
        size,
    })
}

struct Title {
    value: String,
    color: Option<Color>,
    size: f32,
    width: Length,
}

#[derive(Default)]
struct State {
    full: Plain<Shaped>,
    shortened: Option<Shaped>,
    width: Option<f32>,
}

impl<Message> Widget<Message, Theme, Renderer> for Title {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let width = limits.max().width;
        let format = text::Text {
            content: self.value.as_str(),
            bounds: Size::INFINITE,
            font: renderer.default_font(),
            size: Pixels(self.size),
            line_height: Default::default(),
            align_x: Default::default(),
            align_y: iced::alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        };
        if state.full.update(format) || state.width != Some(width) {
            state.shortened = (state.full.min_width() > width).then(|| {
                let visible = ellipsize(format, width);
                Shaped::with_text(format.with_content(&visible))
            });
            state.width = Some(width);
        }
        layout::Node::new(limits.resolve(self.width, Shrink, state.full.min_bounds()))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        if let Some(clip) = viewport.intersection(&layout.bounds()) {
            text_widget::draw(
                renderer,
                defaults,
                layout.bounds(),
                state.shortened.as_ref().unwrap_or(state.full.raw()),
                text_widget::Style { color: self.color },
                &clip,
            );
        }
    }

    fn operate(
        &mut self,
        _: &mut Tree,
        layout: Layout<'_>,
        _: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), &self.value);
    }
}

fn ellipsize(format: text::Text<&str>, width: f32) -> String {
    let ends: Vec<_> = format
        .content
        .grapheme_indices(true)
        .map(|(i, _)| i)
        .collect();
    let count = ends.partition_point(|&end| {
        let candidate = format!("{}…", &format.content[..end]);
        Shaped::with_text(format.with_content(&candidate)).min_width() <= width
    });
    count
        .checked_sub(1)
        .map_or_else(String::new, |i| format!("{}…", &format.content[..ends[i]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::advanced::renderer::Headless;

    #[tokio::test]
    async fn long_titles_follow_row_width_and_keep_graphemes() -> Result<(), &'static str> {
        {
            let mut fonts = iced::advanced::graphics::text::font_system()
                .write()
                .map_err(|_| "could not load desktop fonts")?;
            for font in shadcn_iced::font::all() {
                fonts.load_font(font);
            }
        }
        let renderer =
            <Renderer as Headless>::new(shadcn_iced::font::sans(), Pixels(12.0), Some("tiny-skia"))
                .await
                .ok_or("missing renderer")?;
        let mut title = Title {
            value: "按渠道和模型统计 Token usage and API costs per provider 👩🏽‍💻".into(),
            color: Some(Color::BLACK),
            size: style::TEXT_SIZE as f32,
            width: iced::Fill,
        };
        let mut tree = Tree::new(&title as &dyn Widget<(), Theme, Renderer>);
        for width in [500.0, 95.0, 160.0, 500.0] {
            <Title as Widget<(), Theme, Renderer>>::layout(
                &mut title,
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(width, 50.0)),
            );
            let state = tree.state.downcast_ref::<State>();
            if width == 500.0 {
                assert!(state.shortened.is_none());
            } else {
                let shown = state.shortened.as_ref().ok_or("expected an ellipsis")?;
                assert!(shown.min_width() <= width);
                let visible = ellipsize(state.full.as_text(), width);
                let prefix = visible.strip_suffix('…').ok_or("missing ellipsis")?;
                assert!(
                    title
                        .value
                        .grapheme_indices(true)
                        .any(|(i, _)| &title.value[..i] == prefix)
                );
            }
        }
        Ok(())
    }
}
