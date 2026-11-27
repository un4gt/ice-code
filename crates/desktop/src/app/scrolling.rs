use iced::{
    Rectangle, Task, Vector,
    advanced::widget::{
        Operation, operate,
        operation::{Outcome, Scrollable},
    },
    widget::Id,
};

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
