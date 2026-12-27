use super::Message;
use crate::{motion, popup};
use ice_ui::Element;

pub(crate) fn view(
    menu: Element<'_, Message>,
    inset: f32,
    progress: f32,
    open: bool,
) -> Element<'_, Message> {
    popup::view(
        motion::popover_reveal(progress, open, menu).into(),
        popup::Placement::Suggestions { inset },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Appearance;
    use iced::{
        Event, Font, Pixels, Point, Rectangle, Renderer, Size, Vector,
        advanced::{
            Layout, Shell, clipboard, layout, mouse,
            renderer::Headless,
            widget::{Id, Operation, Tree},
        },
    };
    use std::collections::HashMap;

    #[derive(Default)]
    struct Labels(HashMap<String, Rectangle>);
    impl Operation for Labels {
        fn traverse(&mut self, f: &mut dyn FnMut(&mut dyn Operation)) {
            f(self);
        }
        fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
            self.0.insert(text.to_owned(), bounds);
        }
    }

    #[tokio::test]
    async fn narrow_skill_rows_reserve_the_badge_and_show_the_nested_description()
    -> Result<(), Box<dyn std::error::Error>> {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(12.0), Some("tiny-skia"))
            .await
            .ok_or("missing renderer")?;
        let mut menu = super::super::Menu {
            token: "$".into(),
            request: uuid::Uuid::new_v4(),
            inventory_key: None,
            choices: Vec::new(),
            at_start: true,
            compact: false,
            fresh_session: false,
            selected: 0,
            notice: None,
        };
        let short = "This skill has a long summary that cannot fit into the remaining row width.";
        let full = "Complete skill description from the provider.";
        menu.extend(serde_json::from_value(serde_json::json!({"skills":[{"name":"git-commit","enabled":true,"path":"skills/git-commit","scope":"user","shortDescription":short,"description":full}]}))?, false);
        let mut anchor = view(
            menu.view(
                iced::widget::Id::from("composer-suggestions"),
                Appearance::Light.colors(),
            ),
            4.,
            1.0,
            true,
        );
        let mut tree = Tree::new(&anchor);
        let size = Size::new(300., 280.);
        let viewport = Rectangle::with_size(size);
        let anchor_node =
            layout::Node::new(Size::new(size.width, 40.)).move_to(Point::new(0., 200.));
        let mut popup = anchor
            .as_widget_mut()
            .overlay(
                &mut tree,
                Layout::new(&anchor_node),
                &renderer,
                &viewport,
                Vector::ZERO,
            )
            .ok_or("missing suggestion popup")?;
        let popup = popup.as_overlay_mut();
        let node = popup.layout(&renderer, size);
        let layout = Layout::new(&node);
        let mut labels = Labels::default();
        popup.operate(layout, &renderer, &mut labels);
        let summary = labels.0.get(short).ok_or("missing description")?;
        let badge = labels
            .0
            .get("Personal Skill")
            .ok_or("missing source badge")?;
        assert!(
            summary.width > 0.
                && summary.x + summary.width <= badge.x
                && badge.x + badge.width <= size.width
        );
        let point = summary.center();
        let mut messages = Vec::new();
        popup.update(
            &Event::Mouse(mouse::Event::CursorMoved { position: point }),
            layout,
            mouse::Cursor::Available(point),
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut messages),
        );
        let mut hint = popup
            .overlay(layout, &renderer)
            .ok_or("missing hover tooltip")?;
        let hint = hint.as_overlay_mut();
        let node = hint.layout(&renderer, size);
        // The native tooltip only exposes its label through layout and drawing.
        let mut expected: Element<'_, Message> = iced::widget::text(full).size(12).into();
        let mut tree = Tree::new(&expected);
        let expected = expected.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, size).shrink(iced::Padding::new(8.0)),
        );
        let mut leaf = Layout::new(&node);
        while let Some(child) = leaf.children().next() {
            leaf = child;
        }
        assert_eq!(leaf.bounds().size(), expected.size());
        assert!(leaf.bounds().y + leaf.bounds().height < point.y);
        Ok(())
    }
}
