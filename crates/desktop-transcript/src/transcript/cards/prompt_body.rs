//! Measure the formatted prompt once at the actual bubble width. Only the
//! visible part participates in hit testing when the message is folded.
use super::super::selection;
use super::{ButtonStyle, Colors, Disclosure, Message, i18n, style};
use ice_ui::Element;
use iced::{
    Color, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree},
    },
    gradient,
};

pub(super) fn view<'a>(
    body: Element<'a, Message>,
    key: Disclosure,
    expanded: bool,
    cs: Colors,
) -> Element<'a, Message> {
    let tt = i18n::transcript();
    let label = if expanded { tt.show_less } else { tt.show_more };
    let toggle = style::control(label, ButtonStyle::Quiet)
        .size(shadcn_iced::button::Size::Xs)
        .text_size(style::text_xs())
        .on_press(Message::Toggle(key));
    Element::new(PromptBody {
        body,
        toggle: toggle.into(),
        expanded,
        surface: cs.message_surface,
        preview_height: style::scaled(style::rem(11.0)),
    })
}

struct PromptBody<'a> {
    body: Element<'a, Message>,
    toggle: Element<'a, Message>,
    expanded: bool,
    surface: Color,
    preview_height: f32,
}

impl PromptBody<'_> {
    fn collapsed(&self, height: f32) -> bool {
        !self.expanded && height >= self.preview_height * 2.0
    }

    fn visible(&self, body: Layout<'_>) -> Rectangle {
        let mut bounds = body.bounds();
        if self.collapsed(bounds.height) {
            bounds.height = self.preview_height;
        }
        bounds
    }
}

impl Widget<Message, Theme, Renderer> for PromptBody<'_> {
    fn size(&self) -> Size<Length> {
        self.body.as_widget().size()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.body), Tree::new(&self.toggle)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.body, &self.toggle]);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let body = self
            .body
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        let mut size = body.size();
        if size.height < self.preview_height * 2.0 {
            return layout::Node::with_children(size, vec![body]);
        }
        if !self.expanded {
            size.height = self.preview_height;
        }
        let toggle =
            self.toggle
                .as_widget_mut()
                .layout(&mut tree.children[1], renderer, &limits.loose());
        size.width = size.width.max(toggle.size().width);
        let position = Point::new(
            size.width - toggle.size().width,
            size.height + style::scaled(5.0),
        );
        size.height = position.y + toggle.size().height;
        layout::Node::with_children(size, vec![body, toggle.move_to(position)])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let mut children = layout.children();
        let Some(body) = children.next() else { return };
        if self.collapsed(body.bounds().height) {
            operation.custom(None, self.visible(body), &mut selection::PromptClip);
        }
        operation.traverse(&mut |op| {
            self.body
                .as_widget_mut()
                .operate(&mut tree.children[0], body, renderer, op);
        });
        if let Some(toggle) = children.next() {
            self.toggle
                .as_widget_mut()
                .operate(&mut tree.children[1], toggle, renderer, operation);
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
        let mut children = layout.children();
        let Some(body) = children.next() else { return };
        let (visible, body_cursor) = if self.collapsed(body.bounds().height) {
            let clip = self
                .visible(body)
                .intersection(viewport)
                .unwrap_or_default();
            (
                clip,
                if cursor.is_over(clip) {
                    cursor
                } else {
                    cursor.levitate()
                },
            )
        } else {
            (*viewport, cursor)
        };
        self.body.as_widget_mut().update(
            &mut tree.children[0],
            event,
            body,
            body_cursor,
            renderer,
            clipboard,
            shell,
            &visible,
        );
        if let Some(toggle) = children.next() {
            self.toggle.as_widget_mut().update(
                &mut tree.children[1],
                event,
                toggle,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let mut children = layout.children();
        let Some(body) = children.next() else {
            return mouse::Interaction::None;
        };
        if let Some(visible) = self.visible(body).intersection(viewport)
            && cursor.is_over(visible)
        {
            return self.body.as_widget().mouse_interaction(
                &tree.children[0],
                body,
                cursor,
                &visible,
                renderer,
            );
        }
        if let Some(toggle) = children.next() {
            return self.toggle.as_widget().mouse_interaction(
                &tree.children[1],
                toggle,
                cursor,
                viewport,
                renderer,
            );
        }
        mouse::Interaction::None
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let mut children = layout.children();
        let Some(body) = children.next() else { return };
        let bounds = self.visible(body);
        if self.collapsed(body.bounds().height) {
            if let Some(clip) = bounds.intersection(viewport) {
                renderer.with_layer(clip, |renderer| {
                    let cursor = if cursor.is_over(clip) {
                        cursor
                    } else {
                        cursor.levitate()
                    };
                    self.body.as_widget().draw(
                        &tree.children[0],
                        renderer,
                        theme,
                        defaults,
                        body,
                        cursor,
                        &clip,
                    );
                    let height = style::scaled(style::rem(1.75));
                    let fade = gradient::Linear::new(std::f32::consts::PI)
                        .add_stop(0.0, self.surface.scale_alpha(0.0))
                        .add_stop(1.0, self.surface);
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle {
                                y: bounds.y + bounds.height - height,
                                height,
                                ..bounds
                            },
                            ..Default::default()
                        },
                        fade,
                    );
                });
            }
        } else {
            self.body.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                defaults,
                body,
                cursor,
                viewport,
            );
        }
        if let Some(toggle) = children.next() {
            self.toggle.as_widget().draw(
                &tree.children[1],
                renderer,
                theme,
                defaults,
                toggle,
                cursor,
                viewport,
            );
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let body = layout.children().next()?;
        let visible = if self.collapsed(body.bounds().height) {
            self.visible(body).intersection(viewport)?
        } else {
            *viewport
        };
        self.body.as_widget_mut().overlay(
            &mut tree.children[0],
            body,
            renderer,
            &visible,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::{Conversation, ForkButton, MessageColumn, Transcript};
    use ice::orchestration::{ModelSelection, RunStatus, Workspace};
    use ice_ui::{style::Appearance, test_interface::Interface};

    #[tokio::test]
    async fn prompt_folds_at_rendered_width_and_both_buttons_target_the_same_message()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut workspace = Workspace::default();
        workspace.add_project("p".into(), Default::default(), "Project".into(), None)?;
        workspace.open_thread(
            "t".into(),
            "p".into(),
            "Thread".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "test".into(),
            },
        )?;
        let thread = workspace.thread_mut("t")?;
        thread.begin("user-1".into(), "abcdefgh12345678".repeat(24), None)?;
        thread
            .runs
            .last_mut()
            .ok_or("missing run")?
            .finish(RunStatus::Completed, None);
        let thread = &workspace.threads["t"];
        let mut transcript = Transcript::default();
        let _ = transcript.sync(Some(thread), None, None);
        let mut ui = Interface::new(Size::new(900.0, 1800.0)).await?;
        let mut frame = |transcript: &Transcript, width, input| {
            ui.viewport.width = width;
            let element = transcript.view(
                Conversation {
                    workspace: &workspace,
                    thread: Some(thread),
                    providers: None,
                    pending: None,
                    cached_skills: Vec::new(),
                    citation: None,
                    side_chat_embedded: false,
                },
                None,
                Appearance::Light.colors(),
                Default::default(),
                MessageColumn { left: 0., width },
                ForkButton::Ready,
            );
            ui.prepare(element, input)
        };
        let labels = i18n::transcript();
        let wide = frame(&transcript, 900., None).0;
        assert!(wide.text_bounds(labels.show_more).is_none());

        let mut collapsed_y = 0.0;
        for (expanded, label) in [(false, labels.show_more), (true, labels.show_less)] {
            let button = frame(&transcript, 200., None)
                .0
                .text_bounds(label)
                .ok_or("missing message toggle")?;
            if expanded {
                assert!(button.y > collapsed_y * 2.0);
            } else {
                collapsed_y = button.y;
            }
            let point = button.center();
            let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
            let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
            frame(&transcript, 200., Some((press, point)));
            let (_, messages) = frame(&transcript, 200., Some((release, point)));
            let toggle = messages.into_iter().find(|message|
                matches!(message, Message::Toggle(Disclosure::Prompt(id)) if id == "user-1")
            ).ok_or("missing toggle event")?;
            let _ = transcript.update(toggle, Some(thread), None);
        }
        assert!(
            frame(&transcript, 200., None)
                .0
                .text_bounds(labels.show_more)
                .is_some()
        );
        Ok(())
    }
}
