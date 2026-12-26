//! Variable-height lists inside an existing iced scrollable.
//! The parent owns a Window and applies the value published on redraw. Call
//! Plan::indices before creating any widgets, then pass just those rows to finish.
use std::{collections::HashMap, ops::Range, sync::Arc};

use iced::{
    Element, Event, Fill, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    widget::{Column, Space},
    window,
};

/// A stable identity and an initial height, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub key: u128,
    pub estimate: f32,
}

#[derive(Debug, Clone)]
struct Geometry {
    rows: Arc<[Row]>,
    offsets: Vec<f32>,
    spacing: f32,
    revision: u64,
}

impl Geometry {
    fn new(rows: Arc<[Row]>, spacing: f32, revision: u64, old: Option<&Self>) -> Self {
        let mut offsets = Vec::with_capacity(rows.len() + 1);
        let heights: HashMap<_, _> = old
            .filter(|g| g.revision == revision)
            .into_iter()
            .flat_map(|g| g.rows.iter().enumerate().map(|(i, r)| (r.key, g.height(i))))
            .collect();
        offsets.push(0.0);
        for (i, row) in rows.iter().enumerate() {
            let height = heights.get(&row.key).copied().unwrap_or(row.estimate);
            offsets.push(offsets[i] + height.max(1.0) + spacing);
        }
        Self {
            rows,
            offsets,
            spacing,
            revision,
        }
    }

    fn height(&self, i: usize) -> f32 {
        self.offsets[i + 1] - self.offsets[i] - self.spacing
    }

    fn visible(&self, top: f32, height: f32) -> Range<usize> {
        let start = self
            .offsets
            .partition_point(|y| *y <= top - height)
            .saturating_sub(1);
        let end = self
            .offsets
            .partition_point(|y| *y < top + height * 2.0)
            .min(self.rows.len());
        start.min(end)..end
    }
}

#[derive(Clone, Debug, Default)]
pub struct Window {
    geometry: Option<Arc<Geometry>>,
    visible: Range<usize>,
}

impl Window {
    pub fn geometry_changed(&self, other: &Self) -> bool {
        match (&self.geometry, &other.geometry) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        }
    }
    pub fn measured(&self) -> bool {
        self.geometry.is_some()
    }
    pub fn visible(&self) -> Range<usize> {
        self.visible.clone()
    }

    /// Reuse a cached prefix sum when the caller retains the same row slice.
    /// Change revision on a width, font or other layout change.
    pub fn plan(
        &self,
        rows: Arc<[Row]>,
        spacing: f32,
        revision: u64,
        initial: Range<usize>,
    ) -> Plan {
        let previous = self.geometry.as_ref();
        let unchanged = previous.filter(|g| {
            g.spacing == spacing
                && g.revision == revision
                && (Arc::ptr_eq(&g.rows, &rows) || g.rows == rows)
        });
        let len = rows.len();
        let geometry = match unchanged {
            Some(g) => Arc::clone(g),
            None => Arc::new(Geometry::new(
                rows,
                spacing,
                revision,
                previous.map(Arc::as_ref),
            )),
        };
        let visible = if previous.is_some() {
            self.visible.clone()
        } else {
            initial
        };
        let visible = visible.start.min(len)..visible.end.min(len);
        Plan {
            geometry,
            visible,
            pinned: Vec::new(),
            changed: unchanged.is_none(),
        }
    }
}

pub struct Plan {
    geometry: Arc<Geometry>,
    visible: Range<usize>,
    pinned: Vec<usize>,
    changed: bool,
}

impl Plan {
    /// Keep isolated interactive rows alive without mounting intervening rows.
    pub fn pin(&mut self, index: usize) {
        if index < self.geometry.rows.len()
            && !self.visible.contains(&index)
            && !self.pinned.contains(&index)
        {
            self.pinned.push(index);
            self.pinned.sort_unstable();
        }
    }

    pub fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.pinned
            .iter()
            .copied()
            .take_while(|&i| i < self.visible.start)
            .chain(self.visible.clone())
            .chain(
                self.pinned
                    .iter()
                    .copied()
                    .filter(|&i| i >= self.visible.end),
            )
    }

    pub fn finish<'a, Message: 'a>(
        self,
        children: Vec<Element<'a, Message>>,
        changed: impl Fn(Window) -> Message + 'a,
    ) -> Element<'a, Message> {
        let mut column = Column::new().width(Fill).spacing(self.geometry.spacing);
        let mut indices = Vec::new();
        let mut keys = Vec::new();
        let mut next = 0;
        debug_assert_eq!(children.len(), self.indices().count());
        for (i, child) in self.indices().zip(children) {
            if i > next {
                column = column.push(self.spacer(next, i));
                keys.push(Key::Gap(next));
                indices.push(None);
            }
            column = column.push(child);
            indices.push(Some(i));
            keys.push(Key::Item(self.geometry.rows[i].key));
            next = i + 1;
        }
        if next < self.geometry.rows.len() {
            column = column.push(self.spacer(next, self.geometry.rows.len()));
            indices.push(None);
            keys.push(Key::Gap(next));
        }
        Element::new(List {
            plan: self,
            column,
            keys,
            indices,
            changed: Box::new(changed),
        })
    }

    fn spacer(&self, start: usize, end: usize) -> Space {
        let g = &self.geometry;
        Space::new().height((g.offsets[end] - g.offsets[start] - g.spacing).max(0.0))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Item(u128),
    Gap(usize),
}

struct List<'a, M> {
    plan: Plan,
    column: Column<'a, M>,
    keys: Vec<Key>,
    indices: Vec<Option<usize>>,
    changed: Box<dyn Fn(Window) -> M + 'a>,
}

impl<M> Widget<M, Theme, Renderer> for List<'_, M> {
    fn size(&self) -> Size<Length> {
        self.column.size()
    }
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Vec<Key>>()
    }
    fn state(&self) -> tree::State {
        tree::State::new(self.keys.clone())
    }
    fn children(&self) -> Vec<Tree> {
        self.column.children()
    }
    fn diff(&self, tree: &mut Tree) {
        let old = tree.state.downcast_mut::<Vec<Key>>();
        if *old != self.keys {
            let mut saved: HashMap<_, _> = old
                .drain(..)
                .zip(std::mem::take(&mut tree.children))
                .collect();
            tree.children = self
                .keys
                .iter()
                .map(|key| saved.remove(key).unwrap_or_else(Tree::empty))
                .collect();
            old.clone_from(&self.keys);
        }
        self.column.diff(tree);
    }
    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.column.layout(tree, renderer, limits)
    }
    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.column.operate(tree, layout, renderer, operation);
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.column.update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
        if !matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            return;
        }
        let plan = &self.plan;
        let mut geometry = plan.geometry.clone();
        let mut changes = Vec::new();
        for (node, index) in layout.children().zip(&self.indices) {
            let Some(index) = *index else { continue };
            let height = node.bounds().height.max(1.0);
            let delta = height - geometry.height(index);
            if delta.abs() > 0.1 {
                changes.push((index, delta));
            }
        }
        // Apply all measured deltas in one forward pass.
        if let Some(&(first, _)) = changes.first() {
            let offsets = &mut Arc::make_mut(&mut geometry).offsets;
            let mut updates = changes.iter().peekable();
            let mut shift = 0.0;
            for (index, offset) in offsets.iter_mut().enumerate().skip(first + 1) {
                if let Some(&&(changed, delta)) = updates.peek()
                    && changed < index
                {
                    shift += delta;
                    updates.next();
                }
                *offset += shift;
            }
        }
        let visible = geometry.visible(viewport.y - layout.bounds().y, viewport.height);
        if plan.changed || visible != plan.visible || !changes.is_empty() {
            shell.publish((self.changed)(Window {
                geometry: Some(geometry),
                visible,
            }));
        }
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
        self.column
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }
    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.column
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.column
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_distant_jump_keeps_only_the_window_and_target_mounted() {
        let rows = (0..10_000)
            .map(|key| Row {
                key,
                estimate: 18.0,
            })
            .collect();
        let geometry = Arc::new(Geometry::new(rows, 2.0, 0, None));
        let window = Window {
            visible: geometry.visible(100_000.0, 100.0),
            geometry: Some(geometry.clone()),
        };
        assert_eq!(window.visible(), 4995..5010);
        let mut plan = window.plan(geometry.rows.clone(), 2.0, 0, 0..0);
        plan.pin(4);
        plan.pin(5000);
        plan.pin(9999);
        assert_eq!(plan.indices().count(), 17);
        assert_eq!(plan.indices().next(), Some(4));
        assert_eq!(plan.indices().last(), Some(9999));
    }

    #[test]
    fn measurements_follow_keys_across_reordering_but_not_font_changes() {
        let a = Row {
            key: 5,
            estimate: 20.0,
        };
        let b = Row {
            key: 6,
            estimate: 30.0,
        };
        let mut old = Geometry::new(Arc::from([a, b]), 0.0, 1, None);
        old.offsets = vec![0.0, 5000.0, 5030.0];
        assert_eq!(old.visible(2500.0, 400.0), 0..1);
        let new = Geometry::new(Arc::from([b, a]), 0.0, 1, Some(&old));
        assert_eq!(new.height(1), 5000.0);
        let resized = Geometry::new(Arc::from([b, a]), 0.0, 2, Some(&new));
        assert_eq!(resized.height(1), 20.0);
    }
}
