use iced::{
    Event, Point, Size, Subscription, Task, event,
    keyboard::{self, Key, Modifiers, key::Named},
    window,
};
use serde::{Deserialize, Serialize};

use super::{
    brand,
    settings::keybindings::Keybindings,
    titlebar,
    usage::{Metric, Period},
    workbench::SurfaceKind,
};

#[cfg(windows)]
mod native;

const DEFAULT_WINDOW_SIZE: Size = Size::new(1500.0, 960.0);
const MIN_WINDOW_SIZE: Size = Size::new(850.0, 545.0);
const MIN_VALID_COORD: f32 = -10_000.0;
const MAX_VALID_COORD: f32 = 20_000.0;
#[cfg(windows)]
const STARTUP_UNCLOAK_FRAMES: u8 = 2;
#[cfg(windows)]
const STARTUP_UNCLOAK_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(750);

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartupReveal {
    WaitingForShow,
    WaitingForFrames(u8),
    Revealed,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct WindowState {
    pub(super) width: f32,
    pub(super) height: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) x: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) y: Option<f32>,
    #[serde(default)]
    pub(super) maximized: bool,
}

impl WindowState {
    fn sanitized_size(self) -> Option<Size> {
        (self.width.is_finite()
            && self.height.is_finite()
            && self.width >= MIN_WINDOW_SIZE.width
            && self.height >= MIN_WINDOW_SIZE.height
            && self.width <= MAX_VALID_COORD
            && self.height <= MAX_VALID_COORD)
            .then_some(Size::new(self.width.round(), self.height.round()))
    }

    fn sanitized_position(self) -> Option<Point> {
        let (x, y) = (self.x?, self.y?);
        (x.is_finite()
            && y.is_finite()
            && (MIN_VALID_COORD..=MAX_VALID_COORD).contains(&x)
            && (MIN_VALID_COORD..=MAX_VALID_COORD).contains(&y))
        .then_some(Point::new(x.round(), y.round()))
    }
}

#[derive(Clone, Debug)]
pub(super) enum Message {
    CloseRequested(window::Id),
    Closed(window::Id),
    Resized(window::Id, Size),
    Rescaled(window::Id, f32),
    Moved(window::Id, Point),
    BoundsChecked {
        size: Option<Size>,
        position: Option<Point>,
        maximized: bool,
    },
    Focus(window::Id, bool),
    KeyPress(window::Id, KeyPress),
    Modifiers(window::Id, Modifiers),
    Titlebar(titlebar::Message),
    MainMaximized(bool),
    MainShown(bool),
    #[cfg(windows)]
    RevealTimeout,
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
    Sidebar,
    RightPanel,
    RightPanelExpand,
    Diff,
    Details,
    Terminal,
    Surface(SurfaceKind),
    Settings,
    Usage,
    UsageMetric(Metric),
    UsagePeriod(Period),
    ModelPicker,
    NumberedJump(u8),
    ModelPickerStep(bool),
    Back,
    Forward,
    PreviousThread,
    NextThread,
    Escape,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ShortcutContext {
    pub(super) usage_open: bool,
    pub(super) find_bar_open: bool,
    pub(super) palette_open: bool,
}

pub(super) enum Action {
    Task(Task<Message>),
    Shortcut(Shortcut),
    Modifiers(Modifiers),
    ScaleFactor(f32),
    Quit,
}

pub(super) struct Windows {
    pub(super) main: window::Id,
    pub(super) main_size: Size,
    pub(super) main_maximized: bool,
    normal_size: Size,
    normal_position: Option<Point>,
    #[cfg(windows)]
    startup_reveal: StartupReveal,
}

impl Windows {
    pub(super) fn open_main(
        saved: Option<WindowState>,
        #[cfg(windows)] sender: super::accessibility::Sender,
    ) -> (Self, Task<Message>) {
        let normal_size = saved
            .and_then(WindowState::sanitized_size)
            .unwrap_or(DEFAULT_WINDOW_SIZE);
        let normal_position = saved.and_then(WindowState::sanitized_position);
        let start_maximized = saved.is_some_and(|state| state.maximized);
        let settings = main_settings(normal_size, normal_position);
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
                let recenter: Task<Message> = if normal_position.is_some() {
                    #[cfg(windows)]
                    {
                        native::is_on_monitor(id).then(move |visible| {
                            if !visible && let Some(monitor) = monitor {
                                window::move_to(id, initial_position(size, monitor))
                            } else {
                                Task::none()
                            }
                        })
                    }
                    #[cfg(not(windows))]
                    {
                        Task::none()
                    }
                } else {
                    Task::none()
                };
                let reveal = resize
                    .chain(recenter)
                    .chain(window::set_mode(id, window::Mode::Windowed));
                if start_maximized {
                    reveal
                        .chain(window::maximize(id, true))
                        .chain(window::is_maximized(id).map(Message::MainShown))
                } else {
                    reveal.chain(Task::done(Message::MainShown(false)))
                }
            });
            #[cfg(windows)]
            let show = native::install(id, sender.clone()).chain(show);
            let scale = window::scale_factor(id).map(move |scale| Message::Rescaled(id, scale));
            Task::batch([scale, show])
        });
        (
            Self {
                main,
                main_size,
                main_maximized: start_maximized,
                normal_size,
                normal_position,
                #[cfg(windows)]
                startup_reveal: StartupReveal::WaitingForShow,
            },
            open,
        )
    }

    pub(super) fn saved_state(&self) -> WindowState {
        WindowState {
            width: self.normal_size.width.round(),
            height: self.normal_size.height.round(),
            x: self.normal_position.map(|point| point.x.round()),
            y: self.normal_position.map(|point| point.y.round()),
            maximized: self.main_maximized,
        }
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

    pub(super) fn needs_startup_frame(&self) -> bool {
        #[cfg(windows)]
        {
            matches!(self.startup_reveal, StartupReveal::WaitingForFrames(_))
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    pub(super) fn on_frame(&mut self) -> Task<Message> {
        #[cfg(windows)]
        if let StartupReveal::WaitingForFrames(remaining) = self.startup_reveal {
            if remaining <= 1 {
                self.startup_reveal = StartupReveal::Revealed;
                return native::uncloak(self.main);
            }
            self.startup_reveal = StartupReveal::WaitingForFrames(remaining - 1);
        }
        Task::none()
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
        context: ShortcutContext,
    ) -> Action {
        match message {
            Message::Focus(id, false) if id == self.main => Action::Modifiers(Modifiers::empty()),
            Message::Focus(..) => Action::Task(Task::none()),
            Message::CloseRequested(id) | Message::Closed(id) if id == self.main => Action::Quit,
            Message::CloseRequested(_) | Message::Closed(_) => Action::Task(Task::none()),
            Message::Rescaled(id, scale) if id == self.main => Action::ScaleFactor(scale),
            Message::Rescaled(..) => Action::Task(Task::none()),
            Message::Resized(id, size) => {
                if id == self.main {
                    self.main_size = size;
                    return Action::Task(window::is_maximized(id).map(move |maximized| {
                        Message::BoundsChecked {
                            size: Some(size),
                            position: None,
                            maximized,
                        }
                    }));
                }
                Action::Task(Task::none())
            }
            Message::Moved(id, point) => {
                if id == self.main {
                    return Action::Task(window::is_maximized(id).map(move |maximized| {
                        Message::BoundsChecked {
                            size: None,
                            position: Some(point),
                            maximized,
                        }
                    }));
                }
                Action::Task(Task::none())
            }
            Message::BoundsChecked {
                size,
                position,
                maximized,
            } => {
                self.main_maximized = maximized;
                if !maximized {
                    if let Some(size) = size
                        && size.width.is_finite()
                        && size.height.is_finite()
                        && size.width >= MIN_WINDOW_SIZE.width
                        && size.height >= MIN_WINDOW_SIZE.height
                    {
                        self.normal_size = size;
                    }
                    if let Some(point) = position
                        && point.x.is_finite()
                        && point.y.is_finite()
                        && (MIN_VALID_COORD..=MAX_VALID_COORD).contains(&point.x)
                        && (MIN_VALID_COORD..=MAX_VALID_COORD).contains(&point.y)
                    {
                        self.normal_position = Some(point);
                    }
                }
                Action::Task(Task::none())
            }
            Message::MainMaximized(maximized) => {
                self.main_maximized = maximized;
                Action::Task(Task::none())
            }
            Message::MainShown(maximized) => {
                self.main_maximized = maximized;
                #[cfg(windows)]
                if self.startup_reveal == StartupReveal::WaitingForShow {
                    self.startup_reveal = StartupReveal::WaitingForFrames(STARTUP_UNCLOAK_FRAMES);
                    return Action::Task(Task::perform(
                        async { tokio::time::sleep(STARTUP_UNCLOAK_TIMEOUT).await },
                        |()| Message::RevealTimeout,
                    ));
                }
                Action::Task(Task::none())
            }
            #[cfg(windows)]
            Message::RevealTimeout => {
                if self.startup_reveal != StartupReveal::Revealed {
                    self.startup_reveal = StartupReveal::Revealed;
                    return Action::Task(native::uncloak(self.main));
                }
                Action::Task(Task::none())
            }
            Message::Titlebar(message) => self.update_titlebar(message),
            Message::KeyPress(id, press) if id == self.main => press
                .shortcut(keybindings, context)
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
        Event::Window(window::Event::Moved(point)) => {
            return Some(Message::Moved(id, *point));
        }
        Event::Window(window::Event::Rescaled(scale)) => {
            return Some(Message::Rescaled(id, *scale));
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
    fn shortcut(&self, keybindings: &Keybindings, context: ShortcutContext) -> Option<Shortcut> {
        let shortcut = keybindings.shortcut(&self.key, self.modifiers);
        // The modal layer captures keyboard events. Its own shortcuts still need routing.
        if context.usage_open
            && let Some(shortcut) = shortcut
                .filter(|shortcut| matches!(shortcut, Shortcut::Usage))
                .or_else(|| Shortcut::from_usage_key(&self.key, self.modifiers))
        {
            return (!self.repeat).then_some(shortcut);
        }
        let shortcut = shortcut.or_else(|| match self.key.as_ref() {
            Key::Character(key) if self.modifiers.is_empty() => {
                SurfaceKind::from_key(key).map(Shortcut::Surface)
            }
            _ => None,
        })?;
        (!self.captured
            || (context.find_bar_open && matches!(shortcut, Shortcut::Escape | Shortcut::Find))
            || (context.palette_open
                && matches!(shortcut, Shortcut::Palette | Shortcut::FilePicker))
            || matches!(
                shortcut,
                Shortcut::ModelPickerStep(_)
                    | Shortcut::Terminal
                    | Shortcut::Sidebar
                    | Shortcut::RightPanel
                    | Shortcut::RightPanelExpand
                    | Shortcut::Details
                    | Shortcut::PreviousThread
                    | Shortcut::NextThread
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
        if modifiers.command() && modifiers.alt() && !modifiers.shift() {
            return match key.as_ref() {
                Key::Character("b" | "B") => Some(Self::RightPanel),
                Key::Character("e" | "E") => Some(Self::RightPanelExpand),
                _ => None,
            };
        }
        if modifiers.command() && !modifiers.alt() {
            return match (key.as_ref(), modifiers.shift()) {
                (Key::Character("f"), false) => Some(Self::Find),
                (Key::Character("k"), false) => Some(Self::Palette),
                (Key::Character("p"), false) => Some(Self::FilePicker),
                (Key::Character("f" | "F"), true) => Some(Self::Search),
                (Key::Character("n"), false) => Some(Self::NewThread),
                (Key::Character("o"), false) => Some(Self::OpenFolder),
                (Key::Character("b" | "B"), false) => Some(Self::Sidebar),
                (Key::Character("b" | "B"), true) => Some(Self::Details),
                (Key::Character("d" | "D"), false) => Some(Self::Diff),
                (Key::Character("j"), false) => Some(Self::Terminal),
                (Key::Character(","), false) => Some(Self::Settings),
                (Key::Character("u" | "U"), _) => Some(Self::Usage),
                (Key::Character("m" | "M"), true) => Some(Self::ModelPicker),
                (Key::Character("["), false) => Some(Self::Back),
                (Key::Character("]"), false) => Some(Self::Forward),
                (Key::Character("[" | "{"), true) => Some(Self::PreviousThread),
                (Key::Character("]" | "}"), true) => Some(Self::NextThread),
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

fn main_settings(size: Size, position: Option<Point>) -> window::Settings {
    window::Settings {
        size,
        min_size: Some(MIN_WINDOW_SIZE),
        position: match position {
            Some(point) => window::Position::Specific(point),
            None => window::Position::SpecificWith(initial_position),
        },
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
            Some(Message::KeyPress(_, event)) => event.shortcut(
                &bindings,
                ShortcutContext {
                    usage_open,
                    ..Default::default()
                },
            ),
            _ => None,
        };
        let tokens = press("t", Modifiers::empty(), false);
        assert!(matches!(
            shortcut(tokens.clone(), event::Status::Ignored, false),
            Some(Shortcut::Surface(SurfaceKind::Terminal))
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

    #[test]
    fn window_state_preserves_normal_bounds_across_maximize_and_minimize() {
        let mut windows = Windows {
            main: window::Id::unique(),
            main_size: DEFAULT_WINDOW_SIZE,
            main_maximized: false,
            normal_size: DEFAULT_WINDOW_SIZE,
            normal_position: None,
            #[cfg(windows)]
            startup_reveal: StartupReveal::Revealed,
        };
        let bindings = Keybindings::default();
        let _ = windows.update(
            Message::BoundsChecked {
                size: Some(Size::new(1600.0, 1020.0)),
                position: Some(Point::new(120.0, 80.0)),
                maximized: false,
            },
            &bindings,
            ShortcutContext::default(),
        );
        // Maximizing must not overwrite normal size or position.
        let _ = windows.update(
            Message::BoundsChecked {
                size: Some(Size::new(2560.0, 1400.0)),
                position: Some(Point::new(0.0, 0.0)),
                maximized: true,
            },
            &bindings,
            ShortcutContext::default(),
        );
        // Minimizing on Windows reports -32000 coordinates and 0x0 size; ignore them.
        let _ = windows.update(
            Message::BoundsChecked {
                size: Some(Size::new(0.0, 0.0)),
                position: Some(Point::new(-32_000.0, -32_000.0)),
                maximized: false,
            },
            &bindings,
            ShortcutContext::default(),
        );
        let saved = windows.saved_state();
        assert_eq!(saved.width, 1600.0);
        assert_eq!(saved.height, 1020.0);
        assert_eq!(saved.x, Some(120.0));
        assert_eq!(saved.y, Some(80.0));
        assert!(!saved.maximized);
    }

    #[test]
    fn t3code_aligned_shortcuts_and_capture_guards_route_correctly() {
        let id = window::Id::unique();
        let bindings = Keybindings::default();
        let resolve = |character, modifiers, status, context| match key_event(
            press(character, modifiers, false),
            status,
            id,
        ) {
            Some(Message::KeyPress(_, event)) => event.shortcut(&bindings, context),
            _ => None,
        };
        let idle = ShortcutContext::default();

        assert!(matches!(
            resolve("b", Modifiers::CTRL, event::Status::Ignored, idle),
            Some(Shortcut::Sidebar)
        ));
        assert!(matches!(
            resolve(
                "b",
                Modifiers::CTRL | Modifiers::ALT,
                event::Status::Ignored,
                idle
            ),
            Some(Shortcut::RightPanel)
        ));
        assert!(matches!(
            resolve(
                "e",
                Modifiers::CTRL | Modifiers::ALT,
                event::Status::Ignored,
                idle
            ),
            Some(Shortcut::RightPanelExpand)
        ));
        assert!(matches!(
            resolve("d", Modifiers::CTRL, event::Status::Ignored, idle),
            Some(Shortcut::Diff)
        ));
        assert!(matches!(
            resolve("[", Modifiers::CTRL, event::Status::Ignored, idle),
            Some(Shortcut::Back)
        ));
        assert!(matches!(
            resolve("]", Modifiers::CTRL, event::Status::Ignored, idle),
            Some(Shortcut::Forward)
        ));
        assert!(matches!(
            resolve(
                "{",
                Modifiers::CTRL | Modifiers::SHIFT,
                event::Status::Ignored,
                idle
            ),
            Some(Shortcut::PreviousThread)
        ));
        assert!(matches!(
            resolve(
                "}",
                Modifiers::CTRL | Modifiers::SHIFT,
                event::Status::Ignored,
                idle
            ),
            Some(Shortcut::NextThread)
        ));

        // Captured Ctrl+D (e.g. terminal EOF) must stay captured; layout toggles pass through.
        assert!(resolve("d", Modifiers::CTRL, event::Status::Captured, idle).is_none());
        assert!(matches!(
            resolve(
                "b",
                Modifiers::CTRL | Modifiers::ALT,
                event::Status::Captured,
                idle
            ),
            Some(Shortcut::RightPanel)
        ));
        // Captured Ctrl+P only routes while the command/file palette overlay is open.
        assert!(resolve("p", Modifiers::CTRL, event::Status::Captured, idle).is_none());
        let palette = ShortcutContext {
            palette_open: true,
            ..Default::default()
        };
        assert!(matches!(
            resolve("p", Modifiers::CTRL, event::Status::Captured, palette),
            Some(Shortcut::FilePicker)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn startup_reveal_waits_for_rendered_frames_and_supports_timeout_fallback() {
        let bindings = Keybindings::default();
        let mut windows = Windows {
            main: window::Id::unique(),
            main_size: DEFAULT_WINDOW_SIZE,
            main_maximized: false,
            normal_size: DEFAULT_WINDOW_SIZE,
            normal_position: None,
            startup_reveal: StartupReveal::WaitingForShow,
        };
        assert!(!windows.needs_startup_frame());
        let _ = windows.on_frame();
        assert_eq!(windows.startup_reveal, StartupReveal::WaitingForShow);

        let _ = windows.update(
            Message::MainShown(true),
            &bindings,
            ShortcutContext::default(),
        );
        assert!(windows.main_maximized);
        assert!(windows.needs_startup_frame());
        assert_eq!(
            windows.startup_reveal,
            StartupReveal::WaitingForFrames(STARTUP_UNCLOAK_FRAMES)
        );

        let _ = windows.on_frame();
        assert!(windows.needs_startup_frame());
        assert_eq!(
            windows.startup_reveal,
            StartupReveal::WaitingForFrames(STARTUP_UNCLOAK_FRAMES - 1)
        );

        let _ = windows.on_frame();
        assert!(!windows.needs_startup_frame());
        assert_eq!(windows.startup_reveal, StartupReveal::Revealed);

        let mut timed_out = Windows {
            main: window::Id::unique(),
            main_size: DEFAULT_WINDOW_SIZE,
            main_maximized: false,
            normal_size: DEFAULT_WINDOW_SIZE,
            normal_position: None,
            startup_reveal: StartupReveal::WaitingForFrames(STARTUP_UNCLOAK_FRAMES),
        };
        let _ = timed_out.update(
            Message::RevealTimeout,
            &bindings,
            ShortcutContext::default(),
        );
        assert!(!timed_out.needs_startup_frame());
        assert_eq!(timed_out.startup_reveal, StartupReveal::Revealed);
    }
}
