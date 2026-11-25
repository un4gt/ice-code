use iced::{
    Event, Point, Size, Subscription, Task, event,
    keyboard::{self, Key, Modifiers, key::Named},
    window,
};

use super::{brand, titlebar, workbench::Surface};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Workbench,
    Settings,
    Usage,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Message {
    CloseRequested(window::Id),
    Closed(window::Id),
    Resized(window::Id, Size),
    Shortcut(window::Id, Shortcut),
    Titlebar(titlebar::Message),
    MainMaximized(bool),
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Shortcut {
    Search,
    NewThread,
    OpenFolder,
    Details,
    Terminal,
    Surface(Surface),
    Settings,
    Usage,
    ModelPicker,
    ModelPickerJump(u8),
    ModelPickerStep(bool),
    Back,
    Forward,
    Escape,
}

pub(super) enum Action {
    Task(Task<Message>),
    Shortcut(Shortcut),
    Quit,
}

pub(super) struct Windows {
    main: window::Id,
    settings: Option<window::Id>,
    usage: Option<window::Id>,
    pub(super) main_size: Size,
    pub(super) main_maximized: bool,
}

impl Windows {
    pub(super) fn open_main() -> (Self, Task<Message>) {
        let main_size = Kind::Workbench.settings().size;
        let (main, open) = Kind::Workbench.open();
        (
            Self {
                main,
                settings: None,
                usage: None,
                main_size,
                main_maximized: false,
            },
            open,
        )
    }

    pub(super) fn subscription() -> Subscription<Message> {
        Subscription::batch([
            window::close_requests().map(Message::CloseRequested),
            window::close_events().map(Message::Closed),
            window::resize_events().map(|(id, size)| Message::Resized(id, size)),
            event::listen_with(|event, status, id| {
                let Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event
                else {
                    return None;
                };
                let shortcut =
                    Shortcut::from_key(&key, modifiers).or_else(|| match key.as_ref() {
                        Key::Character(key) if modifiers.is_empty() => {
                            Surface::from_key(key).map(Shortcut::Surface)
                        }
                        _ => None,
                    })?;
                match (shortcut, status) {
                    (shortcut, event::Status::Captured)
                        if !matches!(
                            shortcut,
                            Shortcut::ModelPickerStep(_) | Shortcut::Terminal
                        ) =>
                    {
                        None
                    }
                    _ => Some(Message::Shortcut(id, shortcut)),
                }
            }),
        ])
    }

    pub(super) fn kind(&self, id: window::Id) -> Option<Kind> {
        if id == self.main {
            Some(Kind::Workbench)
        } else if self.settings == Some(id) {
            Some(Kind::Settings)
        } else if self.usage == Some(id) {
            Some(Kind::Usage)
        } else {
            None
        }
    }

    pub(super) fn show(&mut self, kind: Kind) -> Task<Message> {
        let slot = match kind {
            Kind::Workbench => return focus(self.main),
            Kind::Settings => &mut self.settings,
            Kind::Usage => &mut self.usage,
        };
        if let Some(id) = *slot {
            return focus(id);
        }
        let (id, open) = kind.open();
        *slot = Some(id);
        open
    }

    pub(super) fn close(&self, kind: Kind) -> Task<Message> {
        let id = match kind {
            Kind::Workbench => Some(self.main),
            Kind::Settings => self.settings,
            Kind::Usage => self.usage,
        };
        id.map_or_else(Task::none, window::close)
    }

    pub(super) fn update(&mut self, message: Message) -> Action {
        match message {
            Message::CloseRequested(id) | Message::Closed(id) if id == self.main => Action::Quit,
            Message::CloseRequested(id) => Action::Task(window::close(id)),
            Message::Closed(id) => {
                match self.kind(id) {
                    Some(Kind::Settings) => self.settings = None,
                    Some(Kind::Usage) => self.usage = None,
                    _ => {}
                }
                Action::Task(Task::none())
            }
            Message::Resized(id, size) => {
                if id == self.main {
                    self.main_size = size;
                    return Action::Task(window::is_maximized(id).map(Message::MainMaximized));
                }
                Action::Task(Task::none())
            }
            Message::MainMaximized(maximized) => {
                self.main_maximized = maximized;
                Action::Task(Task::none())
            }
            Message::Titlebar(message) => self.update_titlebar(message),
            Message::Shortcut(id, shortcut) if id == self.main => Action::Shortcut(shortcut),
            Message::Shortcut(id, Shortcut::Escape) => Action::Task(window::close(id)),
            Message::Shortcut(..) => Action::Task(Task::none()),
        }
    }

    fn update_titlebar(&self, message: titlebar::Message) -> Action {
        use titlebar::Message::*;

        let task = match message {
            Drag => window::drag(self.main),
            Resize(direction) => window::drag_resize(self.main, direction),
            Minimize => window::minimize(self.main, true),
            ToggleMaximize => window::toggle_maximize(self.main)
                .chain(window::is_maximized(self.main).map(Message::MainMaximized)),
            Close => return Action::Quit,
        };
        Action::Task(task)
    }
}

impl Shortcut {
    pub(in crate::app) const MODEL_PICKER_LABEL: &str = "Ctrl+Shift+M";

    pub(in crate::app) fn from_key(key: &Key, modifiers: Modifiers) -> Option<Self> {
        if modifiers.command() && !modifiers.alt() {
            return match (key.as_ref(), modifiers.shift()) {
                (Key::Character("f"), false) => Some(Self::Search),
                (Key::Character("n"), false) => Some(Self::NewThread),
                (Key::Character("o"), false) => Some(Self::OpenFolder),
                (Key::Character("j"), false) => Some(Self::Terminal),
                (Key::Character("b" | "B"), true) => Some(Self::Details),
                (Key::Character(","), false) => Some(Self::Settings),
                (Key::Character("u" | "U"), true) => Some(Self::Usage),
                (Key::Character("m" | "M"), true) => Some(Self::ModelPicker),
                (
                    Key::Character(digit @ ("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")),
                    false,
                ) => Some(Self::ModelPickerJump(digit.as_bytes()[0] - b'1')),
                _ => None,
            };
        }
        match (key.as_ref(), modifiers.alt()) {
            (Key::Named(Named::ArrowLeft), true) => Some(Self::Back),
            (Key::Named(Named::ArrowRight), true) => Some(Self::Forward),
            (Key::Named(Named::ArrowDown), false) if !modifiers.shift() => {
                Some(Self::ModelPickerStep(true))
            }
            (Key::Named(Named::ArrowUp), false) if !modifiers.shift() => {
                Some(Self::ModelPickerStep(false))
            }
            (Key::Named(Named::Escape), false) => Some(Self::Escape),
            _ => None,
        }
    }
}

impl Kind {
    fn open(self) -> (window::Id, Task<Message>) {
        let settings = self.settings();
        let preferred = settings.size;
        let (id, open) = window::open(settings);
        let open = open.then(move |id| {
            window::monitor_size(id).then(move |monitor| {
                let size = monitor.map_or(preferred, |monitor| fit_to_monitor(preferred, monitor));
                let resize = if size == preferred {
                    Task::none()
                } else {
                    window::resize(id, size)
                };
                resize.chain(window::set_mode(id, window::Mode::Windowed))
            })
        });
        (id, open)
    }

    fn settings(self) -> window::Settings {
        let (size, min_size) = match self {
            Self::Workbench => (Size::new(1440.0, 860.0), Size::new(850.0, 545.0)),
            Self::Settings => (Size::new(1000.0, 720.0), Size::new(700.0, 480.0)),
            Self::Usage => (Size::new(1080.0, 740.0), Size::new(710.0, 480.0)),
        };
        window::Settings {
            size,
            min_size: Some(min_size),
            position: window::Position::SpecificWith(initial_position),
            visible: false,
            decorations: self != Self::Workbench,
            icon: Some(brand::window_icon()),
            exit_on_close_request: false,
            #[cfg(target_os = "windows")]
            platform_specific: window::settings::PlatformSpecific {
                undecorated_shadow: self == Self::Workbench,
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn fit_to_monitor(preferred: Size, monitor: Size) -> Size {
    // Monitor dimensions include the area occupied by native chrome and the taskbar.
    Size::new(
        preferred.width.min((monitor.width - 32.0).max(1.0)),
        preferred.height.min((monitor.height - 80.0).max(1.0)),
    )
}

fn initial_position(preferred: Size, monitor: Size) -> Point {
    let size = fit_to_monitor(preferred, monitor);
    Point::new(
        ((monitor.width - size.width) / 2.0).max(0.0),
        ((monitor.height - size.height - 36.0) / 2.0).max(0.0),
    )
}

fn focus(id: window::Id) -> Task<Message> {
    window::minimize(id, false).chain(window::gain_focus(id))
}
