use iced::{
    Element, Rectangle, Task, Theme, Vector,
    advanced::widget::{
        Operation, operate,
        operation::{Outcome, Scrollable},
    },
    widget::{Id, scrollable},
};
use shadcn_iced::{primitive::scroll_keys, scroll_area, tokens};

mod smooth;

pub(in crate::app) use smooth::smooth;

pub(super) fn vertical<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    configure: impl FnOnce(scrollable::Scrollable<'a, M>) -> scrollable::Scrollable<'a, M>,
) -> Element<'a, M> {
    // Embed the scrollbar so Iced only reserves space when the content overflows.
    let area = scrollable::Scrollable::new(content)
        .direction(scrollable::Direction::Vertical(
            scroll_area::scrollbar().spacing(4),
        ))
        .style(style);
    smooth(scroll_keys(configure(area)).vertical(true))
}

pub(super) fn style(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let mut style = scroll_area::style(theme, status);
    let (vertical, horizontal, opacity) = match status {
        scrollable::Status::Hovered {
            is_vertical_scrollbar_hovered,
            is_horizontal_scrollbar_hovered,
            ..
        } => (
            is_vertical_scrollbar_hovered,
            is_horizontal_scrollbar_hovered,
            0.55,
        ),
        scrollable::Status::Dragged {
            is_vertical_scrollbar_dragged,
            is_horizontal_scrollbar_dragged,
            ..
        } => (
            is_vertical_scrollbar_dragged,
            is_horizontal_scrollbar_dragged,
            0.75,
        ),
        _ => return style,
    };
    let ink = tokens(theme).palette.muted_foreground.scale_alpha(opacity);
    if vertical {
        style.vertical_rail.scroller.background = ink.into();
    }
    if horizontal {
        style.horizontal_rail.scroller.background = ink.into();
    }
    style
}

pub(super) fn locate(scrollable: Id, target: Id) -> Task<Option<f32>> {
    operate(Locate {
        scrollable,
        target,
        content_y: None,
        top: None,
    })
}

struct Locate {
    scrollable: Id,
    target: Id,
    content_y: Option<f32>,
    top: Option<f32>,
}

impl Operation<Option<f32>> for Locate {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Option<f32>>)) {
        if self.top.is_none() {
            operate(self);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        content: Rectangle,
        _: Vector,
        _: &mut dyn Scrollable,
    ) {
        if id == Some(&self.scrollable) {
            self.content_y = Some(content.y);
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.target) {
            self.top = self.content_y.map(|y| (bounds.y - y - 12.0).max(0.0));
        }
    }

    fn finish(&self) -> Outcome<Option<f32>> {
        Outcome::Some(self.top)
    }
}

/// Retain the message crossing the top of the viewport when a panel reflows the transcript.
pub(super) fn reading_anchor(
    id: Id,
    messages: std::collections::HashSet<Id>,
    position: f32,
) -> Task<Option<(Id, f32)>> {
    operate(ReadingAnchor {
        id,
        messages,
        position,
        content_y: None,
        nearest: None,
    })
}

struct ReadingAnchor {
    id: Id,
    messages: std::collections::HashSet<Id>,
    position: f32,
    content_y: Option<f32>,
    nearest: Option<(Id, f32)>,
}

impl Operation<Option<(Id, f32)>> for ReadingAnchor {
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<Option<(Id, f32)>>)) {
        visit(self);
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        content: Rectangle,
        _: Vector,
        _: &mut dyn Scrollable,
    ) {
        if id == Some(&self.id) {
            self.content_y = Some(content.y);
        }
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        let (Some(id), Some(y)) = (id, self.content_y) else {
            return;
        };
        if self.messages.contains(id) {
            let offset = self.position - (bounds.y - y - 12.0).max(0.0);
            if offset >= 0.0
                && self
                    .nearest
                    .as_ref()
                    .is_none_or(|(_, distance)| offset < *distance)
            {
                self.nearest = Some((id.clone(), offset));
            }
        }
    }
    fn finish(&self) -> Outcome<Option<(Id, f32)>> {
        Outcome::Some(self.nearest.clone())
    }
}
