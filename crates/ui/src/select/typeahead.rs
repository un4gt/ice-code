// Copyright (c) 2026 r4ai
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
// Closed-trigger keyboard behavior adapted from shadcn-iced 0.3.1 (MIT).
use iced::{
    Element, Event, Length, Rectangle, Theme, Vector,
    advanced::{
        Clipboard, Shell, Widget,
        layout::{self, Layout},
        overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    keyboard,
    keyboard::key,
    mouse,
    time::Instant,
};
use shadcn_iced::primitive::{focus, listbox};

pub(super) fn trigger<'a, M: Clone + 'a>(
    content: Element<'a, M>,
    options: Vec<(String, M)>,
    current: Option<usize>,
) -> Element<'a, M> {
    Element::new(TypeaheadTrigger {
        content,
        options,
        current,
    })
}

struct TypeaheadTrigger<'a, Message> {
    content: Element<'a, Message>,
    /// The label of the enabled options, and the message selecting them.
    options: Vec<(String, Message)>,
    /// The selected option, in `options`.
    current: Option<usize>,
}

impl<'a, Message: Clone + 'a> Widget<Message, Theme, iced::Renderer>
    for TypeaheadTrigger<'a, Message>
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<listbox::Typeahead>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(listbox::Typeahead::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> iced::Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> iced::Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        // The open list handles (and captures) the keys typed into it.
        if let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event
            && !shell.is_event_captured()
            && !modifiers.control()
            && !modifiers.alt()
            && !modifiers.logo()
        {
            let now = Instant::now();
            let typeahead = tree.state.downcast_ref::<listbox::Typeahead>();

            let typed = match key.as_ref() {
                keyboard::Key::Character(c) => Some(c),
                // While typing ahead, `Space` is part of the search rather
                // than opening the list.
                keyboard::Key::Named(key::Named::Space) if typeahead.is_typing(now) => Some(" "),
                _ => None,
            };

            if let Some(typed) = typed
                && focus::is_focus_within(
                    &mut self.content,
                    &mut tree.children[0],
                    layout,
                    renderer,
                )
            {
                let search = tree
                    .state
                    .downcast_mut::<listbox::Typeahead>()
                    .push(typed, now);

                if let Some(index) = listbox::next_match(
                    search,
                    self.options
                        .iter()
                        .enumerate()
                        .map(|(index, (label, _))| (index, label.as_str())),
                    self.current,
                ) {
                    shell.publish(self.options[index].1.clone());
                    // Until the selection comes back in the next view.
                    self.current = Some(index);
                }

                shell.capture_event();
                return;
            }
        }

        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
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
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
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
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
