use std::{
    cell::Cell,
    collections::HashMap,
    path::{Path, PathBuf},
};

use ice::terminal::{DEFAULT_ID, Event, EventKind, Key, MAX_WRITE_BYTES, Size, Snapshot, Status};
use ice_desktop_i18n as i18n;
use ice_ui::Element;
use ice_ui::tooltip::tooltip;
use iced::{
    Center, Fill, Task,
    widget::{Space, column, container, hover, row, scrollable, stack, text},
};
use shadcn_iced::{button::Size as ButtonSize, icon::lucide};
use tokio::sync::mpsc;

use ice_ui::{
    motion::{self, Spring, SpringParams},
    style::{self, Appearance, ButtonStyle, Colors},
};

pub const MIN_SPLIT: f32 = 0.38;
pub const MAX_SPLIT: f32 = 0.78;

pub mod connection;
mod grid;
mod input;
mod paint;
mod viewport;

use connection::{Command, Target};
use grid::Grid;
use paint::{Metrics, Palette};

#[derive(Clone, Debug)]
pub enum Message {
    Quote(u64),
    Toggle,
    OpenRight,
    Hide,
    Add,
    Select(u32),
    Close,
    Clear,
    Restart,
    Split(f32),
    Viewport(viewport::Message),
    Connection(connection::Message),
    Reconnect(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dock {
    Bottom,
    Right,
}

pub struct Panel {
    project_thread: Option<(String, PathBuf)>,
    tabs: HashMap<String, Tabs>,
    active: Option<Active>,
    hidden: Option<Active>,
    view: u64,
    size: Size,
    metrics: Cell<Option<Metrics>>,
    split: Option<f32>,
    bottom_spring: Spring,
    driver: Option<mpsc::UnboundedSender<Command>>,
    read_only: bool,
    retries: u32,
    resume: bool,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            project_thread: None,
            tabs: HashMap::new(),
            active: None,
            hidden: None,
            view: 0,
            size: Size::default(),
            metrics: Cell::new(None),
            split: None,
            bottom_spring: Spring::settled(0.0, SpringParams::SMOOTH),
            driver: None,
            read_only: false,
            retries: 0,
            resume: false,
        }
    }
}

struct Tabs {
    dock: Option<Dock>,
    selected: u32,
    next: u32,
    entries: Vec<Tab>,
}

pub struct Tab {
    pub number: u32,
    pub closing: bool,
}

struct Active {
    key: Key,
    grid: Option<Grid>,
    // The local manager assigns a new sequence to every change, including
    // clear, resize and restart. Remote streams have a separate lifetime.
    local_sequence: Option<u64>,
    status: Status,
    awaiting_output: bool,
    label: String,
    exit_code: Option<u32>,
    error: Option<String>,
}

impl Panel {
    pub fn is_animating(&self) -> bool {
        self.bottom_spring.is_active()
    }

    pub fn advance_motion(&mut self, dt: f32) {
        self.bottom_spring.step(dt);
        if self.bottom_spring.is_settled()
            && self
                .hidden
                .as_ref()
                .is_some_and(|active| active.local_sequence.is_none())
        {
            self.hidden = None;
        }
    }

    pub fn bottom_visible(&self) -> bool {
        self.dock() == Some(Dock::Bottom) || self.bottom_spring.is_active()
    }

    pub fn animated_split(&self) -> f32 {
        let logical = if self.dock() == Some(Dock::Bottom) {
            1.0
        } else {
            0.0
        };
        let progress = self.bottom_spring.effective(logical).clamp(0.0, 1.0);
        let target = self.split().clamp(MIN_SPLIT, MAX_SPLIT);
        motion::lerp(1.0, target, progress).clamp(0.0, 1.0)
    }

    fn snap_bottom(&mut self) {
        let target = if self.dock() == Some(Dock::Bottom) {
            1.0
        } else {
            0.0
        };
        self.bottom_spring.snap_to(target);
    }

    pub fn has_tabs(&self, thread: &str) -> bool {
        self.tabs.contains_key(thread)
    }

    pub fn prune(&mut self, mut keep: impl FnMut(&str) -> bool) {
        let active = self.project_thread.as_ref().map(|(id, _)| id.as_str());
        self.tabs
            .retain(|id, _| active == Some(id.as_str()) || keep(id));
    }

    pub fn dock(&self) -> Option<Dock> {
        self.current_tabs().and_then(|tabs| tabs.dock)
    }

    pub fn right_tabs(&self) -> Option<(&[Tab], u32)> {
        let tabs = self.current_tabs()?;
        (tabs.dock == Some(Dock::Right)).then_some((&tabs.entries, tabs.selected))
    }

    pub fn selected_status(&self) -> String {
        let locale = i18n::current();
        let pt = locale.panels();
        if self
            .current_tabs()
            .and_then(Tabs::selected)
            .is_some_and(|tab| tab.closing)
        {
            return pt.terminal_closing.into();
        }
        let Some(active) = self.active.as_ref().or(self.hidden.as_ref()) else {
            return pt.terminal_connecting.into();
        };
        match active.status {
            Status::Starting => pt.terminal_starting.into(),
            Status::Running if active.awaiting_output => pt.terminal_starting.into(),
            Status::Running => active.label.clone(),
            Status::Exited => active.exit_code.map_or_else(
                || pt.terminal_exited.into(),
                |code| locale.terminal_exited_code(code),
            ),
            Status::Error => pt.terminal_error.into(),
        }
    }

    pub fn available(&self) -> bool {
        self.project_thread.is_some()
    }

    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    pub fn disconnect(&mut self) {
        self.driver = None;
        self.hidden = None;
        self.view += 1;
        self.resume = self.active.is_some();
        for tabs in self.tabs.values_mut() {
            for tab in &mut tabs.entries {
                tab.closing = false;
            }
        }
        if let Some(active) = &mut self.active {
            active.status = Status::Starting;
            active.local_sequence = None;
        }
    }

    pub fn split(&self) -> f32 {
        self.split.unwrap_or(0.64)
    }

    pub fn sync(
        &mut self,
        target: Option<(&str, &Path)>,
        connect_driver: Option<impl FnOnce() -> connection::Driver>,
    ) -> Task<Message> {
        if self
            .project_thread
            .as_ref()
            .map(|(id, cwd)| (id.as_str(), cwd.as_path()))
            == target
        {
            if self.resume && self.driver.is_none() && connect_driver.is_some() {
                return self.connect(connect_driver, false);
            }
            return Task::none();
        }
        self.resume = false;
        self.project_thread = target.map(|(id, cwd)| (id.to_owned(), cwd.to_owned()));
        self.hidden = None;
        self.snap_bottom();
        self.connect(connect_driver, false)
    }

    pub fn update(
        &mut self,
        message: Message,
        connect_driver: Option<impl FnOnce() -> connection::Driver>,
        appearance: Appearance,
        colors: Colors,
    ) -> Task<Message> {
        if self.read_only
            && matches!(
                message,
                Message::Add | Message::Restart | Message::Clear | Message::Close
            )
        {
            return Task::none();
        }
        match message {
            Message::Reconnect(view) => {
                if self.view == view && self.active.is_some() {
                    self.resume = true;
                    return self.connect(connect_driver, false);
                }
            }
            Message::Toggle => {
                let dock = (self.dock() != Some(Dock::Bottom)).then_some(Dock::Bottom);
                return self.set_dock(dock, connect_driver);
            }
            Message::OpenRight => return self.set_dock(Some(Dock::Right), connect_driver),
            Message::Hide => return self.set_dock(None, connect_driver),
            Message::Add => {
                if let Some(tabs) = self.current_tabs_mut() {
                    let number = tabs.next;
                    tabs.next += 1;
                    tabs.entries.push(Tab {
                        number,
                        closing: false,
                    });
                    tabs.selected = number;
                    return self.connect(connect_driver, false);
                }
            }
            Message::Select(number) => {
                if let Some(tabs) = self.current_tabs_mut()
                    && tabs
                        .entries
                        .iter()
                        .any(|tab| tab.number == number && !tab.closing)
                {
                    if tabs.selected == number {
                        return viewport::focus();
                    }
                    tabs.selected = number;
                    return self.connect(connect_driver, false);
                }
            }
            Message::Close => {
                if let Some(active) = &self.active {
                    let key = active.key.clone();
                    if let Some(tab) = self.current_tabs_mut().and_then(Tabs::selected_mut)
                        && !tab.closing
                    {
                        tab.closing = true;
                        self.command(Command::Close(key));
                    }
                }
            }
            Message::Quote(_) => {}
            Message::Clear => self.command(Command::Clear { view: self.view }),
            Message::Restart => return self.connect(connect_driver, true),
            Message::Split(ratio) => {
                if self.dock() == Some(Dock::Bottom) {
                    self.split = Some(ratio);
                    self.bottom_spring.snap_to(1.0);
                }
            }
            Message::Viewport(message) => self.update_viewport(message),
            Message::Connection(message) => {
                return self.update_connection(message, connect_driver, appearance, colors);
            }
        }
        Task::none()
    }

    fn current_tabs(&self) -> Option<&Tabs> {
        self.tabs.get(&self.project_thread.as_ref()?.0)
    }

    fn current_tabs_mut(&mut self) -> Option<&mut Tabs> {
        self.tabs.get_mut(&self.project_thread.as_ref()?.0)
    }

    fn set_dock(
        &mut self,
        dock: Option<Dock>,
        connect_driver: Option<impl FnOnce() -> connection::Driver>,
    ) -> Task<Message> {
        let Some((thread, _)) = &self.project_thread else {
            return Task::none();
        };
        if dock.is_none() && !self.has_tabs(thread) {
            return Task::none();
        }
        let tabs = self.tabs.entry(thread.clone()).or_insert_with(Tabs::new);
        let previous = std::mem::replace(&mut tabs.dock, dock);
        if let (Some(from), None) = (previous, dock) {
            // Release the viewer as before. Keep at most one local grid, and
            // never subscribe to output or hold a resize lease while hidden.
            self.hidden = self.active.take().filter(|active| {
                (from == Dock::Bottom && motion::is_enabled())
                    || (active.local_sequence.is_some() && active.status == Status::Running)
            });
        }
        match (previous, dock) {
            (_, Some(Dock::Bottom)) => {
                self.bottom_spring
                    .animate_to_with(1.0, SpringParams::SMOOTH);
            }
            (Some(Dock::Bottom), None) => {
                self.bottom_spring
                    .animate_to_with(0.0, SpringParams::SMOOTH.exit());
            }
            (_, Some(Dock::Right)) => {
                self.bottom_spring.snap_to(0.0);
            }
            (Some(Dock::Right), None) | (None, None) => {}
        }
        match (previous, dock) {
            (None, None) => Task::none(),
            (Some(_), Some(_)) => viewport::focus(),
            _ => self.connect(connect_driver, false),
        }
    }

    fn connect(
        &mut self,
        connect_driver: Option<impl FnOnce() -> connection::Driver>,
        restart: bool,
    ) -> Task<Message> {
        let target = self
            .current_tabs()
            .filter(|tabs| tabs.dock.is_some())
            .and_then(Tabs::selected)
            .filter(|tab| !tab.closing)
            .and_then(|tab| {
                self.project_thread.as_ref().map(|(thread, cwd)| Target {
                    key: Key {
                        thread_id: thread.clone(),
                        terminal_id: tab.id(),
                    },
                    cwd: cwd.clone(),
                })
            });
        self.view += 1;
        let resume = std::mem::take(&mut self.resume) && !restart;
        if !resume {
            self.retries = 0;
        }
        let previous = self.active.take();
        if restart || resume || self.driver.is_none() {
            self.hidden = None;
        }
        self.active = target.as_ref().map(|target| Active {
            key: target.key.clone(),
            local_sequence: None,
            grid: previous
                .filter(|active| resume && active.key == target.key)
                .and_then(|active| active.grid),
            status: Status::Starting,
            awaiting_output: true,
            label: "Shell".into(),
            exit_code: None,
            error: None,
        });
        let Some(connect_driver) = connect_driver else {
            return Task::none();
        };
        let start = if self.driver.is_none() && target.is_some() {
            let (driver, task) = connect_driver();
            self.driver = Some(driver);
            task.map(Message::Connection)
        } else {
            Task::none()
        };
        let focus = (target.is_some() && !resume)
            .then(viewport::focus)
            .unwrap_or_else(Task::none);
        self.command(Command::Attach {
            view: self.view,
            target,
            size: self.size,
            restart,
            resume,
        });
        Task::batch([start, focus])
    }

    fn command(&mut self, command: Command) {
        if self.read_only && !matches!(command, Command::Attach { .. }) {
            return;
        }
        if let Some(driver) = &self.driver
            && driver.send(command).is_err()
        {
            self.driver = None;
            if let Some(active) = &mut self.active {
                active.status = Status::Error;
                active.error = Some(i18n::panels().terminal_connection_ended.into());
            }
        }
    }

    fn update_viewport(&mut self, message: viewport::Message) {
        if let viewport::Message::Resize(size) = message {
            self.size = size;
            if self
                .active
                .as_ref()
                .is_some_and(|active| active.status == Status::Running)
            {
                self.command(Command::Resize {
                    view: self.view,
                    size,
                });
            }
            return;
        }
        if self
            .current_tabs()
            .and_then(Tabs::selected)
            .is_some_and(|tab| tab.closing)
        {
            return;
        }
        let Some(active) = &mut self.active else {
            return;
        };
        let Some(grid) = &mut active.grid else { return };
        match message {
            viewport::Message::Input(bytes)
                if !self.read_only && active.status == Status::Running && !bytes.is_empty() =>
            {
                if bytes.len() > MAX_WRITE_BYTES {
                    active.error = Some(i18n::panels().terminal_input_too_large.into());
                    return;
                }
                active.error = None;
                grid.snap_to_bottom();
                self.command(Command::Write {
                    view: self.view,
                    bytes,
                    reply: false,
                });
            }
            viewport::Message::Select { cell, start } => {
                grid.select(cell.col, cell.row, cell.side, start)
            }
            viewport::Message::ClearSelection => grid.clear_selection(),
            viewport::Message::Scroll(lines) => grid.scroll(lines),
            _ => {}
        }
    }

    fn update_connection(
        &mut self,
        message: connection::Message,
        connect_driver: Option<impl FnOnce() -> connection::Driver>,
        appearance: Appearance,
        colors: Colors,
    ) -> Task<Message> {
        match message {
            connection::Message::Attached { view, snapshot } if view == self.view => {
                self.apply_snapshot(&snapshot, true)
            }
            connection::Message::Event { view, event } if view == self.view => {
                if matches!(event.kind, EventKind::Closed) {
                    return self.closed(&event.key, Ok(()), connect_driver);
                }
                self.apply_event(&event, appearance, colors);
            }
            connection::Message::Disconnected { view, error } if view == self.view => {
                if let Some(active) = &mut self.active {
                    active.status = Status::Starting;
                    active.error = Some(error);
                    let delay = std::time::Duration::from_secs(1 << self.retries.min(4));
                    self.retries = self.retries.saturating_add(1);
                    return Task::perform(
                        async move { tokio::time::sleep(delay).await },
                        move |_| Message::Reconnect(view),
                    );
                }
            }
            connection::Message::Failed { view, error } if view == self.view => {
                self.hidden = None;
                if let Some(active) = &mut self.active {
                    if active.status == Status::Starting {
                        active.status = Status::Error;
                    }
                    active.error = Some(error);
                }
            }
            connection::Message::Closed { key, result }
                if self.tabs.get(&key.thread_id).is_some_and(|tabs| {
                    tabs.entries
                        .iter()
                        .any(|tab| tab.closing && tab.id() == key.terminal_id)
                }) =>
            {
                return self.closed(&key, result, connect_driver);
            }
            _ => {}
        }
        Task::none()
    }

    fn apply_snapshot(&mut self, snapshot: &Snapshot, local: bool) {
        let Some(active) = self
            .active
            .as_mut()
            .filter(|active| active.key == snapshot.key)
        else {
            return;
        };
        self.retries = 0;
        active.local_sequence = local.then_some(snapshot.sequence);
        let hidden = self.hidden.take().filter(|hidden| {
            local && hidden.key == snapshot.key && hidden.status == Status::Running
        });
        // A previously ready terminal may have been cleared while detached.
        // An empty screen in that case is not a shell still starting up.
        let was_ready = hidden
            .as_ref()
            .is_some_and(|previous| !previous.awaiting_output);
        if let Some(cached) = hidden.filter(|previous| {
            previous.local_sequence == Some(snapshot.sequence)
                && previous
                    .grid
                    .as_ref()
                    .is_some_and(|grid| grid.size == snapshot.size)
        }) {
            active.grid = cached.grid;
            active.awaiting_output = cached.awaiting_output;
        } else {
            let mut grid = Grid::new(snapshot.size);
            grid.replay(&snapshot.history);
            active.awaiting_output =
                !was_ready && snapshot.status == Status::Running && !grid.has_visible_content();
            active.grid = Some(grid);
        }
        active.status = snapshot.status;
        active.label.clone_from(&snapshot.label);
        active.exit_code = snapshot.exit_code;
        active.error.clone_from(&snapshot.error);
        if active.status == Status::Running && snapshot.size != self.size {
            self.command(Command::Resize {
                view: self.view,
                size: self.size,
            });
        }
    }

    fn apply_event(&mut self, event: &Event, appearance: Appearance, colors: Colors) {
        let Some(active) = self
            .active
            .as_mut()
            .filter(|active| active.key == event.key)
        else {
            return;
        };
        let local = active.local_sequence.is_some();
        active.local_sequence = local.then_some(event.sequence);
        match &event.kind {
            EventKind::Output(text) => {
                if let Some(grid) = &mut active.grid {
                    let metrics = self.metrics.get().unwrap_or_else(|| Metrics::measure(None));
                    let replies = grid.feed(text, Palette::new(appearance, colors), metrics);
                    if active.awaiting_output && grid.has_visible_content() {
                        active.awaiting_output = false;
                    }
                    for bytes in replies {
                        self.command(Command::Write {
                            view: self.view,
                            bytes,
                            reply: true,
                        });
                    }
                }
            }
            EventKind::Resized { size, .. } => {
                if let Some(grid) = &mut active.grid {
                    grid.resize(*size);
                }
            }
            EventKind::Restarted(snapshot) => self.apply_snapshot(snapshot, local),
            EventKind::Cleared => {
                active.awaiting_output = false;
                if let Some(grid) = &mut active.grid {
                    grid.replay("\x1b[H\x1b[2J\x1b[3J");
                }
            }
            EventKind::Exited(code) => {
                active.status = Status::Exited;
                active.awaiting_output = false;
                active.exit_code = *code;
                active.error = None;
            }
            EventKind::Error(error) => {
                active.status = Status::Error;
                active.awaiting_output = false;
                active.error = Some(error.clone());
            }
            EventKind::Closed => {}
        }
    }

    fn closed(
        &mut self,
        key: &Key,
        result: Result<(), String>,
        connect_driver: Option<impl FnOnce() -> connection::Driver>,
    ) -> Task<Message> {
        let Some(tabs) = self.tabs.get_mut(&key.thread_id) else {
            return Task::none();
        };
        let Some(index) = tabs
            .entries
            .iter()
            .position(|tab| tab.id() == key.terminal_id)
        else {
            return Task::none();
        };
        let selected = tabs.selected == tabs.entries[index].number;
        if let Err(error) = result {
            tabs.entries[index].closing = false;
            if let Some(active) = self.active.as_mut().filter(|active| &active.key == key) {
                active.error = Some(error);
            }
            return Task::none();
        }
        let was_current_bottom = self
            .project_thread
            .as_ref()
            .is_some_and(|(thread, _)| *thread == key.thread_id)
            && tabs.dock == Some(Dock::Bottom);
        tabs.entries.remove(index);
        let emptied = tabs.entries.is_empty();
        if emptied {
            self.tabs.remove(&key.thread_id);
        } else if selected {
            tabs.selected = tabs.entries[index.min(tabs.entries.len() - 1)].number;
        }
        if emptied && was_current_bottom {
            if motion::is_enabled() {
                self.hidden = self.active.take();
                if let Some(hidden) = &mut self.hidden {
                    hidden.local_sequence = None;
                }
            } else {
                self.hidden = None;
            }
            self.bottom_spring
                .animate_to_with(0.0, SpringParams::SMOOTH.exit());
        }
        if selected
            && self
                .project_thread
                .as_ref()
                .is_some_and(|(thread, _)| *thread == key.thread_id)
        {
            self.connect(connect_driver, false)
        } else {
            Task::none()
        }
    }

    pub fn quote(&self, view: u64) -> Option<ice::prompt_context::Reference> {
        if view != self.view {
            return None;
        }
        let active = self.active.as_ref()?;
        let grid = active.grid.as_ref()?;
        let (first, last) = grid.selected_rows()?;
        let name = i18n::current().terminal_tab(self.current_tabs()?.selected);
        let label = format!("{name} · {}", active.label);
        Some(ice::prompt_context::Reference::terminal(
            &active.key.terminal_id,
            &label,
            first,
            last,
            grid.selection()?,
        ))
    }

    pub fn view(
        &self,
        appearance: Appearance,
        cs: Colors,
        layout_animating: bool,
        font: Option<&'static str>,
    ) -> Element<'_, Message> {
        let locale = i18n::current();
        let pt = locale.panels();
        let active = self.active.as_ref().or(self.hidden.as_ref());
        let (Some(tabs), Some(active)) = (self.current_tabs(), active) else {
            if self.dock().is_none() && self.bottom_spring.is_active() {
                return container(Space::new()).width(Fill).height(Fill).into();
            }
            return container(text(pt.terminal_connecting).size(12).color(cs.muted))
                .center(Fill)
                .into();
        };
        let closing = tabs.selected().is_some_and(|tab| tab.closing);
        let running = !self.read_only
            && self.active.is_some()
            && active.status == Status::Running
            && !closing;
        let restart = matches!(active.status, Status::Exited | Status::Error) && !closing;
        let on_right = tabs.dock == Some(Dock::Right);
        let tool = |icon, label: &'static str, message| {
            let button = style::icon_control(icon, ButtonStyle::Quiet, message);
            let button = if on_right {
                button.size(ButtonSize::IconXs)
            } else {
                button
            };
            tooltip(button, label)
        };
        let has_selection = self
            .active
            .as_ref()
            .and_then(|active| active.grid.as_ref()?.selected_rows())
            .is_some();
        let tools = row![
            has_selection.then(|| tool(
                lucide::QUOTE,
                i18n::composer().quote,
                Some(Message::Quote(self.view))
            )),
            (!self.read_only).then(|| tool(lucide::PLUS, pt.terminal_new, Some(Message::Add))),
            (!self.read_only && (!on_right || restart)).then(|| tool(
                lucide::ROTATE_CW,
                pt.terminal_restart,
                restart.then_some(Message::Restart)
            )),
            (!self.read_only).then(|| tool(
                lucide::ERASER,
                pt.terminal_clear,
                active.grid.is_some().then_some(Message::Clear)
            )),
            (!self.read_only).then(|| tool(
                lucide::TRASH_2,
                pt.terminal_close,
                (!closing).then_some(Message::Close)
            )),
            tool(
                if on_right {
                    lucide::CHEVRON_LEFT
                } else {
                    lucide::CHEVRON_DOWN
                },
                if on_right {
                    pt.terminal_back_to_surfaces
                } else {
                    locale.workbench().hide_terminal
                },
                Some(Message::Hide)
            ),
        ]
        .spacing(if on_right { 1 } else { 3 })
        .align_y(Center);
        let metrics = match self.metrics.get() {
            Some(metrics) if metrics.font == font => metrics,
            _ => {
                let metrics = Metrics::measure(font);
                self.metrics.set(Some(metrics));
                metrics
            }
        };
        let viewport = viewport::view(
            active.grid.as_ref(),
            Palette::new(appearance, cs),
            metrics,
            running,
            (!layout_animating).then_some(self.size),
        )
        .map(Message::Viewport);
        let error = active
            .error
            .as_deref()
            .map(|error| container(text(error).size(12).color(cs.danger)).padding([2, 8]));
        if on_right {
            let tools = container(tools)
                .padding(1)
                .style(move |theme| container::Style {
                    background: Some(cs.background.into()),
                    border: iced::border::rounded(6).width(1).color(cs.border_subtle),
                    shadow: ice_ui::subtle_shadow(theme),
                    ..Default::default()
                });
            let toolbar = container(tools).padding(8).align_right(Fill);
            // Keep long prompts and the cursor readable. The same corner still
            // reveals the controls on hover without taking a row from the PTY.
            let width = if self.read_only {
                44.0
            } else if restart {
                144.0
            } else {
                120.0
            };
            let width = if has_selection { width + 26.0 } else { width };
            let height = 44.0;
            let toolbar: Element<'_, Message> = if active
                .grid
                .as_ref()
                .is_some_and(|grid| grid.occupied_top_right(width, height, metrics))
            {
                let target = Space::new().width(width).height(height);
                container(hover(target, toolbar)).align_right(Fill).into()
            } else {
                toolbar.into()
            };
            // Keep the viewport mounted so it can receive focus and report the
            // settled PTY size while the shell loads its profile.
            let waiting = match active.status {
                Status::Starting => active.grid.is_none(),
                Status::Running => active.awaiting_output,
                Status::Exited | Status::Error => false,
            };
            let starting = (waiting && active.error.is_none() && !closing).then(|| {
                container(text(pt.terminal_starting).size(12).color(cs.muted)).center(Fill)
            });
            return column![error, stack![viewport, starting, toolbar]]
                .height(Fill)
                .into();
        }

        let mut tab_strip = row![].spacing(2).align_y(Center);
        for tab in &tabs.entries {
            let selected = tabs.selected == tab.number;
            let variant = if selected {
                ButtonStyle::Selected
            } else {
                ButtonStyle::Quiet
            };
            tab_strip = tab_strip.push(
                style::control(locale.terminal_tab(tab.number), variant)
                    .text_size(12.0)
                    .on_press_maybe(
                        (!tab.closing && !selected).then_some(Message::Select(tab.number)),
                    ),
            );
        }
        let tabs = scrollable(tab_strip).direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(0).scroller_width(0),
        ));
        let status = self.selected_status();
        let terminal_icon = tooltip(lucide::TERMINAL.sized(15).color(cs.muted), status.clone());
        let header = row![
            terminal_icon,
            tabs,
            Space::new().width(Fill),
            text(status).size(12).color(cs.muted),
            tools
        ]
        .padding([2, 8])
        .spacing(7)
        .align_y(Center);
        column![header, error, viewport].height(Fill).into()
    }
}

impl Tabs {
    fn new() -> Self {
        Self {
            dock: None,
            selected: 1,
            next: 2,
            entries: vec![Tab {
                number: 1,
                closing: false,
            }],
        }
    }

    fn selected(&self) -> Option<&Tab> {
        self.entries.iter().find(|tab| tab.number == self.selected)
    }

    fn selected_mut(&mut self) -> Option<&mut Tab> {
        self.entries
            .iter_mut()
            .find(|tab| tab.number == self.selected)
    }
}

impl Tab {
    fn id(&self) -> String {
        if self.number == 1 {
            DEFAULT_ID.to_owned()
        } else {
            format!("term-{}", self.number)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::terminal::Event;

    #[test]
    fn reopening_local_terminal_reuses_only_an_unchanged_grid()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut panel = Panel::default();
        let no_driver: Option<fn() -> connection::Driver> = None;
        let appearance = Appearance::Light;
        let colors = appearance.colors();
        let _ = panel.sync(Some(("thread", Path::new("."))), no_driver);
        let (send, mut commands) = mpsc::unbounded_channel();
        let driver = || (send.clone(), Task::none());
        let _ = panel.update(Message::OpenRight, Some(driver), appearance, colors);
        let Command::Attach {
            target: Some(target),
            ..
        } = commands.try_recv()?
        else {
            return Err("missing attach".into());
        };
        let mut snapshot = Snapshot {
            key: target.key,
            cwd: target.cwd,
            size: panel.size,
            status: Status::Running,
            pid: Some(1234),
            history: "PS > ".into(),
            sequence: 1,
            exit_code: None,
            label: "pwsh".into(),
            updated_at: String::new(),
            error: None,
        };
        let attach = |panel: &mut Panel, snapshot: &Snapshot| {
            let message = connection::Message::Attached {
                view: panel.view,
                snapshot: std::sync::Arc::new(snapshot.clone()),
            };
            let _ = panel.update(
                Message::Connection(message),
                Some(driver),
                appearance,
                colors,
            );
            panel
                .active
                .as_ref()
                .and_then(|active| active.grid.as_ref())
                .map(|grid| grid.generation)
        };
        let original = attach(&mut panel, &snapshot).ok_or("missing grid")?;
        assert_eq!(panel.selected_status(), "pwsh");
        snapshot.sequence += 1;
        snapshot.history.push_str("ok");
        let output = Event {
            key: snapshot.key.clone(),
            sequence: snapshot.sequence,
            kind: EventKind::Output("ok".into()),
        };
        panel.apply_event(&output, appearance, colors);
        let mut reopen =
            |panel: &mut Panel, snapshot: &Snapshot| -> Result<_, Box<dyn std::error::Error>> {
                let _ = panel.update(Message::Hide, Some(driver), appearance, colors);
                assert!(matches!(
                    commands.try_recv()?,
                    Command::Attach { target: None, .. }
                ));
                assert!(panel.active.is_none());
                let _ = panel.update(Message::OpenRight, Some(driver), appearance, colors);
                assert!(matches!(
                    commands.try_recv()?,
                    Command::Attach {
                        target: Some(_),
                        restart: false,
                        ..
                    }
                ));
                attach(panel, snapshot).ok_or_else(|| "missing grid".into())
            };
        assert_eq!(reopen(&mut panel, &snapshot)?, original);
        snapshot.sequence += 1;
        snapshot.history.push_str("\r\nbackground output");
        let updated = reopen(&mut panel, &snapshot)?;
        assert_ne!(updated, original);
        snapshot.sequence += 1;
        snapshot.history.clear();
        let cleared = reopen(&mut panel, &snapshot)?;
        assert_ne!(cleared, updated);
        assert_eq!(panel.selected_status(), "pwsh");
        snapshot.size.cols += 1;
        assert_ne!(reopen(&mut panel, &snapshot)?, cleared);
        Ok(())
    }

    #[test]
    fn reconnect_ignores_previous_views_and_read_only_controls()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut panel = Panel::default();
        let target = Some(("same-id", Path::new("/home/test")));
        let appearance = Appearance::Light;
        let colors = appearance.colors();
        let no_driver: Option<fn() -> connection::Driver> = None;
        let _ = panel.sync(target, no_driver);
        let (send, mut queue) = mpsc::unbounded_channel();
        let _ = panel.update(
            Message::OpenRight,
            Some(|| (send, Task::none())),
            appearance,
            colors,
        );
        let Command::Attach {
            view,
            target: Some(first),
            resume: false,
            ..
        } = queue.try_recv()?
        else {
            return Err("missing attach".into());
        };
        panel.disconnect();
        panel.set_read_only(true);
        let (send, mut queue) = mpsc::unbounded_channel();
        let _ = panel.sync(target, Some(|| (send, Task::none())));
        let Command::Attach {
            view: next,
            resume: true,
            ..
        } = queue.try_recv()?
        else {
            return Err("missing resume".into());
        };
        assert_ne!(view, next);
        let late = connection::Message::Event {
            view,
            event: std::sync::Arc::new(Event {
                key: first.key,
                sequence: 11,
                kind: EventKind::Closed,
            }),
        };
        for message in [
            Message::Connection(late),
            Message::Reconnect(view),
            Message::Clear,
            Message::Close,
            Message::Restart,
            Message::Add,
        ] {
            let _ = panel.update(message, no_driver, appearance, colors);
        }
        assert_eq!(panel.right_tabs().map(|(tabs, _)| tabs.len()), Some(1));
        assert_eq!(panel.view, next);
        assert!(queue.is_empty());
        Ok(())
    }
}
