//! Publish the live Iced widget tree to Windows UI Automation on demand.
use ::windows::Win32::{Foundation::HWND, UI::HiDpi::GetDpiForWindow};
pub use accesskit::Role;
use accesskit::{
    Action, ActionData, ActionHandler, ActionRequest, ActivationHandler, Node, NodeId, TreeId,
    TreeInfo, TreeUpdate,
};
use accesskit_windows::SubclassingAdapter;
use iced_core::{
    Event as IcedEvent, Rectangle, Vector, mouse,
    widget::{
        Id, Operation,
        operation::{Focusable, Outcome, Scrollable},
    },
    window::{Event as WindowEvent, Id as WindowId},
};
use iced_futures::{Subscription, event, futures::stream};
use iced_runtime::{Task, task::widget as operate, window};
use std::{
    cell::RefCell,
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    time::{Duration, Instant},
};

pub type Sender<M> = tokio::sync::mpsc::UnboundedSender<Event<M>>;
const ROOT: NodeId = NodeId(0);
const POLL_INTERVAL: Duration = Duration::from_millis(200);
thread_local! {static ADAPTER:RefCell<Option<SubclassingAdapter>>=const {RefCell::new(None)};}

struct Handler<M>(Sender<M>);
impl<M: Send + 'static> ActivationHandler for Handler<M> {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        let _ = self.0.send(Event::Activate);
        None
    }
}
impl<M: Send + 'static> ActionHandler for Handler<M> {
    fn do_action(&mut self, request: ActionRequest) {
        let _ = self.0.send(Event::Action(request));
    }
}

pub(crate) fn install<M: Send + 'static>(hwnd: HWND, sender: Sender<M>) {
    ADAPTER.with(|a| {
        *a.borrow_mut() = Some(SubclassingAdapter::new(
            hwnd,
            Handler(sender.clone()),
            Handler(sender),
        ))
    });
}

#[derive(Clone, Debug)]
pub enum Event<M> {
    Activate,
    Poll,
    ScheduledPoll,
    Action(ActionRequest),
    Captured(Scene<M>),
}
pub enum Output<M> {
    Bridge(Event<M>),
    Message(M),
}

#[derive(Clone, Debug)]
pub struct Control<M> {
    role: Role,
    label: String,
    value: Option<String>,
    pub selected: Option<bool>,
    pub click: Option<M>,
}

impl<M> Control<M> {
    pub fn new(role: Role, label: &str) -> Self {
        Self {
            role,
            label: label.into(),
            value: None,
            selected: None,
            click: None,
        }
    }
    pub fn button(label: &str, message: M) -> Self {
        Self {
            click: Some(message),
            ..Self::new(Role::Button, label)
        }
    }
    pub fn value(mut self, value: String) -> Self {
        self.value = Some(value);
        self
    }
}

#[derive(Clone, Debug)]
struct Entry<M> {
    id: Id,
    parent: NodeId,
    control: Control<M>,
    bounds: Rectangle,
    enabled: bool,
}
#[derive(Clone, Debug)]
pub struct Scene<M> {
    entries: Vec<Entry<M>>,
    focus: Option<NodeId>,
}

fn node_id(id: &Id) -> NodeId {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    NodeId(h.finish().max(1))
}
impl<M> Default for Scene<M> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            focus: None,
        }
    }
}

impl<M> Scene<M> {
    fn tree(&self, scale: f64) -> TreeUpdate {
        let mut children = HashMap::<NodeId, Vec<NodeId>>::new();
        for entry in &self.entries {
            children
                .entry(entry.parent)
                .or_default()
                .push(node_id(&entry.id));
        }
        let mut nodes = Vec::new();
        let mut root = Node::new(Role::Window);
        root.set_label("Ice Code");
        root.set_children(children.remove(&ROOT).unwrap_or_default());
        nodes.push((ROOT, root));
        for e in &self.entries {
            let id = node_id(&e.id);
            let mut node = Node::new(e.control.role);
            node.set_label(e.control.label.clone());
            if let Some(value) = &e.control.value {
                node.set_value(value.clone());
                node.add_action(Action::SetValue);
            }
            if let Some(selected) = e.control.selected {
                node.set_selected(selected);
            }
            if e.enabled {
                node.add_action(Action::Focus);
            }
            if e.control.click.is_some() {
                if e.enabled {
                    node.add_action(Action::Click);
                } else {
                    node.set_disabled();
                }
            }
            let b = e.bounds;
            node.set_bounds(accesskit::Rect::new(
                b.x as f64 * scale,
                b.y as f64 * scale,
                (b.x + b.width) as f64 * scale,
                (b.y + b.height) as f64 * scale,
            ));
            if let Some(children) = children.remove(&id) {
                node.set_children(children);
            }
            nodes.push((id, node));
        }
        TreeUpdate {
            nodes,
            tree: Some(TreeInfo::new(ROOT)),
            tree_id: TreeId::ROOT,
            focus: self.focus.unwrap_or(ROOT),
        }
    }
}

pub struct Bridge<M> {
    pub sender: Sender<M>,
    pub active: bool,
    dirty: bool,
    busy: bool,
    scheduled: bool,
    last_poll: Option<Instant>,
    last: Scene<M>,
}
impl<M: Clone + Send + 'static> Bridge<M> {
    pub fn new() -> (Self, Task<Event<M>>) {
        let (sender, rx) = tokio::sync::mpsc::unbounded_channel();
        let stream = stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) });
        (
            Self {
                sender,
                active: false,
                dirty: false,
                busy: false,
                scheduled: false,
                last_poll: None,
                last: Scene::default(),
            },
            Task::stream(stream),
        )
    }

    pub fn should_poll(&mut self) -> bool {
        if !self.active {
            return false;
        }
        if self.busy || self.scheduled {
            self.dirty = true;
            return false;
        }
        true
    }

    fn schedule_poll(&mut self) -> Task<Output<M>> {
        self.dirty = true;
        if self.scheduled {
            return Task::none();
        }
        self.scheduled = true;
        let delay = self
            .last_poll
            .and_then(|last| POLL_INTERVAL.checked_sub(last.elapsed()))
            .unwrap_or(Duration::ZERO);
        Task::perform(tokio::time::sleep(delay), |_| {
            Output::Bridge(Event::ScheduledPoll)
        })
    }

    pub fn subscription(&self) -> Subscription<Event<M>> {
        if self.active {
            event::listen_with(|event, _, _| {
                matches!(
                    event,
                    IcedEvent::Mouse(
                        mouse::Event::ButtonPressed(_)
                            | mouse::Event::ButtonReleased(_)
                            | mouse::Event::WheelScrolled { .. }
                    ) | IcedEvent::Keyboard(_)
                        | IcedEvent::Touch(_)
                        | IcedEvent::Window(WindowEvent::Resized(_) | WindowEvent::Focused)
                )
                .then_some(Event::Poll)
            })
        } else {
            Subscription::none()
        }
    }
    pub fn update(
        &mut self,
        event: Event<M>,
        id: WindowId,
        controls: impl FnOnce() -> HashMap<Id, Control<M>>,
        set_value: impl FnOnce(&Id, String) -> Option<M>,
    ) -> Task<Output<M>> {
        let mut focus = None;
        match event {
            Event::Activate => {
                self.active = true;
                self.dirty = false;
            }
            Event::Poll if !self.active => return Task::none(),
            Event::Poll if self.busy => {
                self.dirty = true;
                return Task::none();
            }
            Event::Poll
                if self
                    .last_poll
                    .is_some_and(|last| last.elapsed() < POLL_INTERVAL) =>
            {
                return self.schedule_poll();
            }
            Event::Poll => {
                self.dirty = false;
            }
            Event::ScheduledPoll => {
                self.scheduled = false;
                if !self.active || !self.dirty || self.busy {
                    return Task::none();
                }
                self.dirty = false;
            }
            Event::Captured(scene) => {
                self.busy = false;
                self.last = scene.clone();
                let publish = window::run(id, move |win| {
                    let Ok(handle) = win.window_handle() else {
                        return;
                    };
                    let window::raw_window_handle::RawWindowHandle::Win32(raw) = handle.as_raw()
                    else {
                        return;
                    };
                    // The runtime owns this live HWND for the duration of the callback.
                    let dpi = unsafe { GetDpiForWindow(HWND(raw.hwnd.get() as _)) };
                    let events = ADAPTER.with(|a| {
                        a.borrow_mut().as_mut().and_then(|adapter| {
                            adapter.update_if_active(|| scene.tree(f64::from(dpi) / 96.0))
                        })
                    });
                    if let Some(events) = events {
                        events.raise();
                    }
                })
                .discard();
                return if self.dirty {
                    let next = self.schedule_poll();
                    publish.chain(next)
                } else {
                    publish
                };
            }
            Event::Action(request) => {
                let Some(entry) = self
                    .last
                    .entries
                    .iter()
                    .find(|e| node_id(&e.id) == request.target_node && e.enabled)
                else {
                    return Task::none();
                };
                match request.action {
                    Action::Focus => {
                        self.dirty = false;
                        focus = Some(entry.id.clone());
                    }
                    Action::Click => {
                        return entry
                            .control
                            .click
                            .clone()
                            .map_or_else(Task::none, |m| Task::done(Output::Message(m)));
                    }
                    Action::SetValue => {
                        if let Some(ActionData::Value(value)) = request.data {
                            return set_value(&entry.id, value.into())
                                .map_or_else(Task::none, |m| Task::done(Output::Message(m)));
                        }
                    }
                    _ => return Task::none(),
                }
            }
        }
        self.busy = true;
        self.last_poll = Some(Instant::now());
        operate(Inspect {
            controls: controls(),
            scene: Scene::default(),
            parent: None,
            next: None,
            translation: Vector::ZERO,
            scroll: None,
            focus,
        })
        .map(|s| Output::Bridge(Event::Captured(s)))
    }
}

struct Inspect<M> {
    controls: HashMap<Id, Control<M>>,
    scene: Scene<M>,
    parent: Option<usize>,
    next: Option<usize>,
    translation: Vector,
    scroll: Option<Vector>,
    focus: Option<Id>,
}
impl<M> Inspect<M> {
    fn record(&mut self, id: Option<&Id>, bounds: Rectangle) -> Option<usize> {
        let id = id?;
        let control = self.controls.remove(id)?;
        let index = self.scene.entries.len();
        self.scene.entries.push(Entry {
            id: id.clone(),
            parent: self
                .parent
                .map_or(ROOT, |i| node_id(&self.scene.entries[i].id)),
            control,
            bounds: bounds - self.translation,
            enabled: false,
        });
        Some(index)
    }
}
impl<M: Clone + Send + 'static> Operation<Scene<M>> for Inspect<M> {
    fn finish(&self) -> Outcome<Scene<M>> {
        let mut scene = self.scene.clone();
        if let Some(dialog) = scene
            .entries
            .iter()
            .rposition(|e| e.control.role == Role::Dialog)
        {
            let mut visible = std::collections::HashSet::new();
            let dialog_id = node_id(&scene.entries[dialog].id);
            scene.entries.retain_mut(|entry| {
                let id = node_id(&entry.id);
                if id == dialog_id {
                    entry.parent = ROOT;
                } else if !visible.contains(&entry.parent) {
                    return false;
                }
                visible.insert(id);
                true
            });
            scene.focus = scene
                .focus
                .filter(|id| visible.contains(id))
                .or(Some(dialog_id));
        }
        Outcome::Some(scene)
    }
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<Scene<M>>)) {
        let parent = self.parent;
        let offset = self.translation;
        self.parent = self.next.take().or(parent);
        if let Some(scroll) = self.scroll.take() {
            self.translation += scroll;
        }
        visit(self);
        self.parent = parent;
        self.translation = offset;
    }
    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.next = self.record(id, bounds);
    }
    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        self.next = self.record(id, bounds);
        self.scroll = Some(translation);
    }
    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        let index = self.record(id, bounds).or(self.parent);
        let entry = index.map(|i| &mut self.scene.entries[i]);
        if let Some(target) = &self.focus {
            if entry.as_ref().is_some_and(|e| &e.id == target) {
                state.focus();
            } else {
                state.unfocus();
            }
        }
        if let Some(entry) =
            entry.filter(|e| e.control.click.is_some() || e.control.value.is_some())
        {
            entry.enabled = true;
            if state.is_focused() {
                self.scene.focus = Some(node_id(&entry.id));
            }
        }
    }
}
