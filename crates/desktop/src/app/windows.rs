use iced::{
    Event, Point, Size, Subscription, Task, event,
    keyboard::{self, Key, Modifiers, key::Named},
    window,
};

use super::{
    brand,
    settings::keybindings::Keybindings,
    titlebar,
    usage::{Metric, Period},
    workbench::Surface,
};

#[cfg(windows)]
mod native;

#[derive(Clone, Debug)]
pub(super) enum Message {
    CloseRequested(window::Id),
    Closed(window::Id),
    Resized(window::Id, Size),
    Focus(window::Id, bool),
    KeyPress(window::Id, KeyPress),
    Modifiers(window::Id, Modifiers),
    Titlebar(titlebar::Message),
    MainMaximized(bool),
}

#[derive(Clone, Debug)]
pub(super) struct KeyPress {
    pub(super) key: Key,
    pub(super) modifiers: Modifiers,
    pub(super) repeat: bool,
    pub(super) captured: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Shortcut {
    Search,
    Find,
    Palette,
    FilePicker,
    NewThread,
    OpenFolder,
    Details,
    Terminal,
    Surface(Surface),
    Settings,
    Usage,
    UsageMetric(Metric),
    UsagePeriod(Period),
    ModelPicker,
    NumberedJump(u8),
    ModelPickerStep(bool),
    Back,
    Forward,
    Escape,
}

pub(super) enum Action {
    Task(Task<Message>),
    Shortcut(Shortcut),
    Modifiers(Modifiers),
    Quit,
}

pub(super) struct Windows {
    pub(super) main: window::Id,
    pub(super) main_size: Size,
    pub(super) main_maximized: bool,
}

impl Windows {
    pub(super) fn open_main(
        #[cfg(windows)] sender: super::accessibility::Sender,
    ) -> (Self, Task<Message>) {
        let settings = main_settings();
        let main_size = settings.size;
        let (main, open) = window::open(settings);
        let open = open.then(move |id| {
            let show = window::monitor_size(id).then(move |monitor| {
                let size = monitor.map_or(main_size, |monitor| fit_to_monitor(main_size, monitor));
                let resize = if size == main_size {
                    Task::none()
                } else {
                    window::resize(id, size)
                };
                resize.chain(window::set_mode(id, window::Mode::Windowed))
            });
            #[cfg(windows)]
            let show = native::install(id, sender.clone()).chain(show);
            show
        });
        (
            Self {
                main,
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
            event::listen_with(key_event),
        ])
    }

    pub(super) fn is_main(&self, id: window::Id) -> bool {
        self.main == id
    }

    pub(super) fn focus_main(&self) -> Task<Message> {
        #[cfg(windows)]
        let restore = native::restore(self.main);
        #[cfg(not(windows))]
        let restore = window::minimize(self.main, false);
        restore.chain(window::gain_focus(self.main))
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        keybindings: &Keybindings,
        usage_open: bool,
        find_bar_open: bool,
    ) -> Action {
        match message {
            Message::Focus(id, false) if id == self.main => Action::Modifiers(Modifiers::empty()),
            Message::Focus(..) => Action::Task(Task::none()),
            Message::CloseRequested(id) | Message::Closed(id) if id == self.main => Action::Quit,
            Message::CloseRequested(_) | Message::Closed(_) => Action::Task(Task::none()),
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
            Message::KeyPress(id, press) if id == self.main => press
                .shortcut(keybindings, usage_open, find_bar_open)
                .map_or_else(|| Action::Task(Task::none()), Action::Shortcut),
            Message::Modifiers(id, modifiers) if id == self.main => Action::Modifiers(modifiers),
            Message::Modifiers(..) | Message::KeyPress(..) => Action::Task(Task::none()),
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

fn key_event(event: Event, status: event::Status, id: window::Id) -> Option<Message> {
    match &event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            return Some(Message::Modifiers(id, *modifiers));
        }
        Event::Window(window::Event::Unfocused) => {
            return Some(Message::Focus(id, false));
        }
        Event::Window(window::Event::Focused) => return Some(Message::Focus(id, true)),
        _ => {}
    }
    let Event::Keyboard(keyboard::Event::KeyPressed {
        key,
        modifiers,
        repeat,
        ..
    }) = event
    else {
        return None;
    };
    Some(Message::KeyPress(
        id,
        KeyPress {
            key,
            modifiers,
            repeat,
            captured: status == event::Status::Captured,
        },
    ))
}

impl KeyPress {
    fn shortcut(
        &self,
        keybindings: &Keybindings,
        usage_open: bool,
        find_bar_open: bool,
    ) -> Option<Shortcut> {
        let shortcut = keybindings.shortcut(&self.key, self.modifiers);
        // The modal layer captures keyboard events. Its own shortcuts still need routing.
        if usage_open
            && let Some(shortcut) = shortcut
                .filter(|shortcut| matches!(shortcut, Shortcut::Usage))
                .or_else(|| Shortcut::from_usage_key(&self.key, self.modifiers))
        {
            return (!self.repeat).then_some(shortcut);
        }
        let shortcut = shortcut.or_else(|| match self.key.as_ref() {
            Key::Character(key) if self.modifiers.is_empty() => {
                Surface::from_key(key).map(Shortcut::Surface)
            }
            _ => None,
        })?;
        (!self.captured
            || (find_bar_open && matches!(shortcut, Shortcut::Escape))
            || matches!(
                shortcut,
                Shortcut::ModelPickerStep(_)
                    | Shortcut::Terminal
                    | Shortcut::Palette
                    | Shortcut::Find
            ))
        .then_some(shortcut)
    }
}

impl Shortcut {
    pub(in crate::app) const MODEL_PICKER_LABEL: &str = "Ctrl+Shift+M";

    fn from_usage_key(key: &Key, modifiers: Modifiers) -> Option<Self> {
        if modifiers.is_empty() {
            let metric = match key.as_ref() {
                Key::Character("c") => Metric::Cost,
                Key::Character("t") => Metric::Tokens,
                _ => return None,
            };
            return Some(Self::UsageMetric(metric));
        }
        if modifiers.command() && modifiers.shift() && !modifiers.alt() {
            let period = match key.as_ref() {
                Key::Character("1" | "!") => Period::Day,
                Key::Character("2" | "@") => Period::Week,
                Key::Character("3" | "#") => Period::Month,
                Key::Character("4" | "$") => Period::Quarter,
                _ => return None,
            };
            return Some(Self::UsagePeriod(period));
        }
        None
    }

    pub(in crate::app) fn from_key(key: &Key, modifiers: Modifiers) -> Option<Self> {
        if modifiers.command() && !modifiers.alt() {
            return match (key.as_ref(), modifiers.shift()) {
                (Key::Character("f"), false) => Some(Self::Find),
                (Key::Character("k"), false) => Some(Self::Palette),
                (Key::Character("p"), false) => Some(Self::FilePicker),
                (Key::Character("f" | "F"), true) => Some(Self::Search),
                (Key::Character("n"), false) => Some(Self::NewThread),
                (Key::Character("o"), false) => Some(Self::OpenFolder),
                (Key::Character("j"), false) => Some(Self::Terminal),
                (Key::Character("b" | "B"), true) => Some(Self::Details),
                (Key::Character(","), false) => Some(Self::Settings),
                (Key::Character("u" | "U"), _) => Some(Self::Usage),
                (Key::Character("m" | "M"), true) => Some(Self::ModelPicker),
                (
                    Key::Character(digit @ ("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")),
                    false,
                ) if modifiers == Modifiers::COMMAND => {
                    Some(Self::NumberedJump(digit.as_bytes()[0] - b'1'))
                }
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

fn main_settings() -> window::Settings {
    window::Settings {
        size: Size::new(1440.0, 860.0),
        min_size: Some(Size::new(850.0, 545.0)),
        position: window::Position::SpecificWith(initial_position),
        visible: false,
        decorations: false,
        icon: Some(brand::window_icon()),
        exit_on_close_request: false,
        #[cfg(target_os = "windows")]
        platform_specific: window::settings::PlatformSpecific {
            undecorated_shadow: true,
            ..Default::default()
        },
        ..Default::default()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn press(character: &'static str, modifiers: Modifiers, repeat: bool) -> Event {
        let key = Key::Character(character.into());
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat,
        })
    }

    #[test]
    fn captured_usage_shortcuts_only_route_while_the_overlay_is_open() {
        let id = window::Id::unique();
        let bindings = Keybindings::default();
        let shortcut = |event, status, usage_open| match key_event(event, status, id) {
            Some(Message::KeyPress(_, event)) => event.shortcut(&bindings, usage_open, false),
            _ => None,
        };
        let tokens = press("t", Modifiers::empty(), false);
        assert!(matches!(
            shortcut(tokens.clone(), event::Status::Ignored, false),
            Some(Shortcut::Surface(Surface::Terminal))
        ));
        assert!(shortcut(tokens.clone(), event::Status::Captured, false).is_none());
        assert!(matches!(
            shortcut(tokens, event::Status::Captured, true),
            Some(Shortcut::UsageMetric(Metric::Tokens))
        ));
        let period = press("1", Modifiers::CTRL | Modifiers::SHIFT, false);
        assert!(matches!(
            shortcut(period, event::Status::Captured, true),
            Some(Shortcut::UsagePeriod(Period::Day))
        ));
        let repeat = press("t", Modifiers::empty(), true);
        assert!(shortcut(repeat, event::Status::Captured, true).is_none());
    }
}
