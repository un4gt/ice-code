use std::path::Path;

use ice_ui::{
    context_menu,
    menu::{item, menu},
};
use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    widget::Space,
};
use shadcn_iced::icon::lucide;
use uuid::Uuid;

use super::{
    super::file_actions::{Link, reveal_label},
    Message,
};
use crate::app::i18n::Locale;

pub(super) fn wrap<'a>(
    paragraph: Element<'a, String>,
    root: Option<&'a Path>,
    message: Uuid,
    locale: Locale,
    activate: fn(String) -> Message,
) -> Element<'a, Message> {
    let Some(root) = root else {
        return paragraph.map(activate);
    };
    Element::new(Links {
        paragraph,
        root,
        message,
        locale,
        activate,
        menu: None,
    })
}

struct Links<'a> {
    paragraph: Element<'a, String>,
    root: &'a Path,
    message: Uuid,
    locale: Locale,
    activate: fn(String) -> Message,
    menu: Option<Element<'static, Message>>,
}

#[derive(Default)]
struct State {
    message: Uuid,
    target: Option<Link>,
}

fn actions(target: &Link, locale: Locale) -> Element<'static, Message> {
    let tt = locale.transcript();
    let mut options = menu()
        .item(
            item(tt.open_in_editor)
                .icon(lucide::PENCIL)
                .on_select(Message::OpenFileInEditor(target.clone())),
        )
        .item(
            item(reveal_label(locale))
                .icon(lucide::FOLDER_TREE)
                .on_select(Message::RevealFile(target.absolute.clone())),
        );
    if let Some(path) = &target.relative {
        let path = path
            .to_string_lossy()
            .replace(std::path::MAIN_SEPARATOR, "/");
        options = options.item(
            item(tt.copy_relative_path)
                .on_select(Message::Copy(format!("{path}{}", target.position))),
        );
    }
    let full = format!("{}{}", target.absolute.display(), target.position);
    context_menu(
        Space::new(),
        options.item(item(tt.copy_full_path).on_select(Message::Copy(full))),
    )
    .into()
}

impl Widget<Message, Theme, Renderer> for Links<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(State {
            message: self.message,
            target: None,
        })
    }
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.paragraph), Tree::empty()]
    }
    fn diff(&self, tree: &mut Tree) {
        tree.children[0].diff(&self.paragraph);
        let state = tree.state.downcast_mut::<State>();
        if state.message != self.message {
            state.message = self.message;
            state.target = None;
            tree.children[1] = Tree::empty();
        }
    }
    fn size(&self) -> Size<Length> {
        self.paragraph.as_widget().size()
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.menu = tree
            .state
            .downcast_ref::<State>()
            .target
            .as_ref()
            .map(|target| actions(target, self.locale));
        if let Some(menu) = &mut self.menu {
            tree.children[1].diff(&*menu);
        }
        self.paragraph
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.paragraph
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
        if let Some(menu) = &mut self.menu {
            menu.as_widget_mut()
                .operate(&mut tree.children[1], layout, renderer, operation);
        }
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let paragraph = self.paragraph.as_widget_mut();
        if matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right))
        ) {
            if !cursor.is_over(layout.bounds()) || !cursor.is_over(*viewport) {
                return;
            }
            // Let the shaped rich text hit-test its own spans, including wrapped links.
            // Use a private shell so probing the target never activates the link.
            let mut links = Vec::new();
            for probe in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                paragraph.update(
                    &mut tree.children[0],
                    &Event::Mouse(probe),
                    layout,
                    cursor,
                    renderer,
                    clipboard,
                    &mut Shell::new(&mut links),
                    viewport,
                );
            }
            let Some(target) = links
                .first()
                .and_then(|href| Link::resolve(href, self.root))
            else {
                return;
            };
            let menu = actions(&target, self.locale);
            tree.children[1] = Tree::new(&menu);
            self.menu = Some(menu);
            tree.state.downcast_mut::<State>().target = Some(target);
        }
        if let Some(menu) = &mut self.menu {
            menu.as_widget_mut().update(
                &mut tree.children[1],
                event,
                layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            if shell.is_event_captured() {
                return;
            }
        }
        let mut links = Vec::new();
        let mut inner = Shell::new(&mut links);
        paragraph.update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            &mut inner,
            viewport,
        );
        shell.merge(inner, self.activate);
    }
    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.paragraph.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.paragraph.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.menu.as_mut()?.as_widget_mut().overlay(
            &mut tree.children[1],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn right_click_uses_the_hit_markdown_span_after_a_view_rebuild()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::app::workbench::interaction_tests::Interface;
        use iced::{
            Point,
            widget::{rich_text, span},
        };
        let root = std::env::current_dir()?;
        let view = || {
            wrap(
                rich_text(vec![
                    span("FIRST").link("first.rs".to_owned()),
                    span("  "),
                    span("SECOND").link("./sub/second%20file.rs#L4C2".to_owned()),
                    span("    "),
                    span("WEB").link("https://example.org".to_owned()),
                ])
                .size(16)
                .on_link_click(std::convert::identity)
                .into(),
                Some(&root),
                uuid::Uuid::nil(),
                Locale::En,
                Message::OpenLink,
            )
        };
        let mut ui = Interface::new(Size::new(700.0, 340.0)).await?;
        let left = mouse::Button::Left;
        let right = mouse::Button::Right;
        let press = |b| Event::Mouse(mouse::Event::ButtonPressed(b));
        let release = |b| Event::Mouse(mouse::Event::ButtonReleased(b));
        let second = Point::new(72.0, 8.0);
        ui.prepare(view(), Some((press(left), second)));
        let (_, messages) = ui.prepare(view(), Some((release(left), second)));
        assert!(
            matches!(messages.as_slice(), [Message::OpenLink(href)] if href.contains("second"))
        );
        let (_, messages) = ui.prepare(view(), Some((press(right), second)));
        assert!(messages.is_empty());
        let (labels, _) = ui.prepare(view(), None);
        let copy = labels.at("Copy relative path").ok_or("missing link menu")?;
        ui.prepare(view(), Some((press(left), copy)));
        let (_, messages) = ui.prepare(view(), Some((release(left), copy)));
        assert!(
            matches!(messages.as_slice(), [Message::Copy(path)] if path == "sub/second file.rs:4:2"),
            "{messages:?}"
        );
        Ok(())
    }
}
