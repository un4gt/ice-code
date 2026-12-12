//! Publish the live Iced widget tree to Windows UI Automation on demand.
use super::{
    backend::Backend,
    workbench::{self, Workbench},
};
use ::windows::Win32::{Foundation::HWND, UI::HiDpi::GetDpiForWindow};
use accesskit::{
    Action, ActionData, ActionHandler, ActionRequest, ActivationHandler, Node, NodeId, Role,
    TreeId, TreeInfo, TreeUpdate,
};
use accesskit_windows::SubclassingAdapter;
use iced::{
    Rectangle, Subscription, Task, Vector,
    advanced::widget::{
        Operation, operate,
        operation::{Focusable, Outcome, Scrollable},
    },
    widget::Id,
    window,
};
use std::{
    cell::RefCell,
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    time::{Duration, Instant},
};

pub(super) type Sender = tokio::sync::mpsc::UnboundedSender<Event>;
const ROOT: NodeId = NodeId(0);
const POLL_INTERVAL: Duration = Duration::from_millis(200);
thread_local! {static ADAPTER:RefCell<Option<SubclassingAdapter>>=const {RefCell::new(None)};}

struct Handler(Sender);
impl ActivationHandler for Handler {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        let _ = self.0.send(Event::Activate);
        None
    }
}
impl ActionHandler for Handler {
    fn do_action(&mut self, request: ActionRequest) {
        let _ = self.0.send(Event::Action(request));
    }
}

pub(super) fn install(hwnd: HWND, sender: Sender) {
    ADAPTER.with(|a| {
        *a.borrow_mut() = Some(SubclassingAdapter::new(
            hwnd,
            Handler(sender.clone()),
            Handler(sender),
        ))
    });
}

#[derive(Clone, Debug)]
pub(super) enum Event {
    Activate,
    Poll,
    ScheduledPoll,
    Action(ActionRequest),
    Captured(Scene),
}
pub(super) enum Output {
    Bridge(Event),
    Workbench(workbench::Message),
}

#[derive(Clone, Debug)]
pub(in crate::app) struct Control {
    role: Role,
    label: String,
    value: Option<String>,
    pub(in crate::app) selected: Option<bool>,
    pub(in crate::app) click: Option<workbench::Message>,
}

impl Control {
    pub(in crate::app) fn new(role: Role, label: &str) -> Self {
        Self {
            role,
            label: label.into(),
            value: None,
            selected: None,
            click: None,
        }
    }
    pub(in crate::app) fn button(label: &str, message: workbench::Message) -> Self {
        Self {
            click: Some(message),
            ..Self::new(Role::Button, label)
        }
    }
    pub(in crate::app) fn value(mut self, value: String) -> Self {
        self.value = Some(value);
        self
    }
}

#[derive(Clone, Debug)]
struct Entry {
    id: Id,
    parent: NodeId,
    control: Control,
    bounds: Rectangle,
    enabled: bool,
}
#[derive(Clone, Debug, Default)]
pub(super) struct Scene {
    entries: Vec<Entry>,
    focus: Option<NodeId>,
}

fn node_id(id: &Id) -> NodeId {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    NodeId(h.finish().max(1))
}
impl Scene {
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

pub(super) struct Bridge {
    pub(super) sender: Sender,
    pub(super) active: bool,
    dirty: bool,
    busy: bool,
    scheduled: bool,
    last_poll: Option<Instant>,
    last: Scene,
}
impl Bridge {
    pub(super) fn new() -> (Self, Task<Event>) {
        let (sender, rx) = tokio::sync::mpsc::unbounded_channel();
        let stream =
            iced::futures::stream::unfold(
                rx,
                |mut rx| async move { rx.recv().await.map(|e| (e, rx)) },
            );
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

    pub(super) fn should_poll(&mut self) -> bool {
        if !self.active {
            return false;
        }
        if self.busy || self.scheduled {
            self.dirty = true;
            return false;
        }
        true
    }

    fn schedule_poll(&mut self) -> Task<Output> {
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

    pub(super) fn subscription(&self) -> Subscription<Event> {
        if self.active {
            iced::event::listen_with(|event, _, _| {
                matches!(
                    event,
                    iced::Event::Mouse(
                        iced::mouse::Event::ButtonPressed(_)
                            | iced::mouse::Event::ButtonReleased(_)
                            | iced::mouse::Event::WheelScrolled { .. }
                    ) | iced::Event::Keyboard(_)
                        | iced::Event::Touch(_)
                        | iced::Event::Window(window::Event::Resized(_) | window::Event::Focused)
                )
                .then_some(Event::Poll)
            })
        } else {
            Subscription::none()
        }
    }
    pub(super) fn update(
        &mut self,
        event: Event,
        id: window::Id,
        wb: &Workbench,
        backend: &Backend,
    ) -> Task<Output> {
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
                            .map_or_else(Task::none, |m| Task::done(Output::Workbench(m)));
                    }
                    Action::SetValue => {
                        if let Some(ActionData::Value(value)) = request.data {
                            return Workbench::accessible_value(&entry.id, value.into())
                                .map_or_else(Task::none, |m| Task::done(Output::Workbench(m)));
                        }
                    }
                    _ => return Task::none(),
                }
            }
        }
        self.busy = true;
        self.last_poll = Some(Instant::now());
        operate(Inspect {
            controls: wb.accessible_controls(backend),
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

struct Inspect {
    controls: HashMap<Id, Control>,
    scene: Scene,
    parent: Option<usize>,
    next: Option<usize>,
    translation: Vector,
    scroll: Option<Vector>,
    focus: Option<Id>,
}
impl Inspect {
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
impl Operation<Scene> for Inspect {
    fn finish(&self) -> Outcome<Scene> {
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
    fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<Scene>)) {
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
